//! Discover namespace boundaries without opening homes or creating missing paths.
use super::*;
use cowboy_provider_sdk::backend::{backend_parts, legacy_backend};

pub(super) struct Root {
    pub path: PathBuf,
    pub provider: String,
    pub backend: Option<String>,
}

fn children(path: &Path) -> Result<Vec<String>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => ensure!(result?.is_dir(), "invalid credential namespace"),
    }
    let mut children = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("invalid credential name"))?
                .to_owned();
            validate_plugin_id(&name)?;
            children.push(name);
        }
    }
    Ok(children)
}

impl MachinePluginStore {
    pub(super) fn credential_roots(&self) -> Result<Vec<Root>> {
        roots(&self.auth_root)
    }
}

// Legacy maintenance requests cannot release references, delete credentials
// or uninstall a runtime still needed by a Backend-qualified home.
pub(super) fn ensure_legacy_maintenance(root: &Path, provider: &str) -> Result<()> {
    let mapped = legacy_backend(provider);
    for entry in roots(root)? {
        if let Some(backend) = entry.backend {
            ensure!(
                entry.provider != provider && mapped != Some(backend.as_str()),
                "Backend credentials require scoped maintenance"
            );
        }
    }
    Ok(())
}

fn roots(root: &Path) -> Result<Vec<Root>> {
    let legacy = root.join("providers");
    let explicit = root.join("backends");
    let mut seen = BTreeSet::new();
    let mut roots = Vec::new();
    for provider in children(&legacy)? {
        if let Some(id) = legacy_backend(&provider) {
            seen.insert(id.to_owned());
        }
        roots.push(Root {
            path: legacy.join(&provider),
            provider,
            backend: None,
        });
    }
    for runtime in children(&explicit)? {
        let base = explicit.join(&runtime);
        for backend in children(&base)? {
            let id = format!("{runtime}.{backend}");
            ensure!(
                backend_parts(&id).is_some() && seen.insert(id.clone()),
                "invalid or duplicate Backend scope"
            );
            roots.push(Root {
                path: base.join(backend),
                provider: runtime.clone(),
                backend: Some(id),
            });
        }
    }
    Ok(roots)
}
