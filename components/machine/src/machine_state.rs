use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};

/// The configured Machine root can be a compatibility symlink. Resolve it
/// once at startup, before joining any service-owned names. Resolving a
/// descendant instead would follow links below the trusted boundary.
pub(crate) fn canonical_root(path: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(path)
        .with_context(|| format!("creating Machine state root {}", path.display()))?;
    path.canonicalize()
        .with_context(|| format!("resolving Machine state root {}", path.display()))
}
