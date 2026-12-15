//! Transition wiring only. Callers name both control-plane variables
//! explicitly: never translate an entire environment (Zion memory has an
//! independent namespace).

use std::ffi::OsString;
use std::path::PathBuf;

pub use crate::service_identity::prefer_matrix_path;

/// All Controller CLI consumers must resolve the same default before looking
/// for configuration, identity, the database or the Operator endpoint.
pub fn service_data_dir() -> PathBuf {
    service_data_dir_at("/var/lib/matrix".into(), "/var/lib/cowboy".into())
}

fn service_data_dir_at(matrix: PathBuf, cowboy: PathBuf) -> PathBuf {
    // An existing directory named Matrix need not be our Controller (in
    // particular on hosts that ran the legacy memory service). Keep an
    // existing Cowboy root until a Matrix Service identity exists or the
    // operator explicitly supplies the new path.
    if matrix
        .join("service-id")
        .try_exists()
        .is_ok_and(|exists| !exists)
        && cowboy.try_exists().unwrap_or(true)
    {
        cowboy
    } else {
        prefer_matrix_path(matrix, cowboy)
    }
}

/// Preserve detached workers' existing rendezvous directory across upgrades,
/// even while its socket file is temporarily absent.
pub fn machine_runtime_socket() -> PathBuf {
    runtime_socket(
        "/run/user/1000/matrix/matrix-machine.sock".into(),
        "/run/user/1000/cowboy/cowboy-machine.sock".into(),
    )
}

pub fn machine_usage_socket() -> PathBuf {
    runtime_socket(
        "/run/matrix/provider-usage.sock".into(),
        "/run/cowboy/provider-usage.sock".into(),
    )
}

fn runtime_socket(matrix: PathBuf, cowboy: PathBuf) -> PathBuf {
    let absent = |path: &std::path::Path| {
        std::fs::symlink_metadata(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    };
    if absent(&matrix)
        && absent(&cowboy)
        && prefer_matrix_path(
            matrix.parent().unwrap_or(&matrix).to_path_buf(),
            cowboy.parent().unwrap_or(&cowboy).to_path_buf(),
        ) == cowboy.parent().unwrap_or(&cowboy)
    {
        cowboy
    } else {
        prefer_matrix_path(matrix, cowboy)
    }
}

/// Select the environment variable for a Clap argument. An explicitly set
/// Matrix value (even an empty or invalid one) wins; parsing must diagnose it
/// rather than quietly falling back to an older value.
pub fn env_name(matrix: &'static str, cowboy: &'static str) -> &'static str {
    if std::env::var_os(matrix).is_some() || std::env::var_os(cowboy).is_none() {
        matrix
    } else {
        cowboy
    }
}

/// Read the same pair for configuration consumers outside Clap.
pub fn env_os(matrix: &str, cowboy: &str) -> Option<OsString> {
    std::env::var_os(matrix).or_else(|| std::env::var_os(cowboy))
}

/// Keep the CLI, Controller runtime and its startup diagnostics in agreement.
pub fn tokio_workers() -> Option<String> {
    env_os("MATRIX_TOKIO_WORKERS", "COWBOY_TOKIO_WORKERS")?
        .into_string()
        .ok()
}

/// Only registry-selected adapter keys are translated. Keep the worker-facing
/// key unchanged until every retained adapter understands the new spelling.
pub fn adapter_env(key: &str) -> Option<String> {
    match key.strip_prefix("COWBOY_ACP_") {
        Some(suffix) => env_os(&format!("MATRIX_ACP_{suffix}"), key)?
            .into_string()
            .ok(),
        None => std::env::var(key).ok(),
    }
}

pub fn disabled_providers() -> String {
    env_os(
        "MATRIX_MACHINE_DISABLED_PROVIDERS",
        "COWBOY_MACHINE_DISABLED_PROVIDERS",
    )
    .and_then(|value| value.into_string().ok())
    .unwrap_or_default()
}

#[cfg(feature = "full")]
mod sqlite {
    use std::path::Path;

    /// Infer a database only when the selected state directory already has
    /// one. Never create a competing empty database or search another root.
    /// If both names exist, an explicit database URL is required.
    pub fn existing_url(root: &Path) -> anyhow::Result<Option<String>> {
        use anyhow::Context as _;
        let mut found = None;
        for name in ["matrix.sqlite3", "cowboy.sqlite3"] {
            let path = root.join(name);
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(error).with_context(|| format!("checking {}", path.display()));
                }
            };
            anyhow::ensure!(
                metadata.is_file(),
                "{} is not a regular database file; supply --database-url explicitly",
                path.display()
            );
            anyhow::ensure!(
                found.is_none(),
                "both matrix.sqlite3 and cowboy.sqlite3 exist in {}; supply --database-url explicitly",
                root.display()
            );
            found = Some(path);
        }
        found
            .map(|path| {
                // Resolve the actual selected file (including parent
                // directory symlinks) before constructing the SQLx URL.
                let path = std::fs::canonicalize(&path)
                    .with_context(|| format!("resolving {}", path.display()))?;
                // SQLx percent-decodes the database path, not a URL authority.
                // Encode path segments so ? and % in a directory name are
                // not interpreted as connection options or an escape.
                let path = url::Url::from_file_path(&path)
                    .map_err(|()| anyhow::anyhow!("SQLite database path is not a file URL"))?;
                Ok(format!("sqlite://{}", path.path()))
            })
            .transpose()
    }
}

#[cfg(feature = "full")]
pub use sqlite::existing_url as existing_sqlite_url;

#[cfg(test)]
mod namespace_tests {
    use super::*;

    #[test]
    fn matrix_env_only_falls_back_when_absent() {
        const PRIMARY: &str = "MATRIX_TOKIO_WORKERS";
        const LEGACY: &str = "COWBOY_TOKIO_WORKERS";
        if let Ok(expected) = std::env::var("MATRIX_TEST_EXPECTED") {
            let key = env_name(PRIMARY, LEGACY);
            assert_eq!(adapter_env("COWBOY_ACP_CODEX_CMD"), tokio_workers());
            assert_eq!(adapter_env("ZION_CONFIG").as_deref(), Some("independent"));
            assert_eq!(key, if expected == "7" { LEGACY } else { PRIMARY });
            assert_eq!(
                tokio_workers().as_deref(),
                (expected != "absent").then_some(expected.as_str())
            );
            return;
        }
        for (primary, legacy, expected) in [
            (None, None, "absent"),
            (None, Some("7"), "7"),
            (Some("4"), None, "4"),
            (Some("4"), Some("7"), "4"),
            (Some(""), Some("7"), ""),
            (Some("invalid"), Some("7"), "invalid"),
        ] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .arg("--exact")
                .arg("config::compat::namespace_tests::matrix_env_only_falls_back_when_absent")
                .env_clear()
                .env("ZION_CONFIG", "independent")
                .env("MATRIX_TEST_EXPECTED", expected);
            if let Some(value) = primary {
                child.env(PRIMARY, value).env("MATRIX_ACP_CODEX_CMD", value);
            }
            if let Some(value) = legacy {
                child.env(LEGACY, value).env("COWBOY_ACP_CODEX_CMD", value);
            }
            let output = child.output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout}"
            );
        }
    }

    #[test]
    fn fresh_service_prefers_matrix_without_shadowing_existing_cowboy_state() {
        let root = tempfile::tempdir().unwrap();
        let matrix = root.path().join("matrix");
        let cowboy = root.path().join("cowboy");
        let choose = || service_data_dir_at(matrix.clone(), cowboy.clone());
        assert_eq!(choose(), matrix);
        std::fs::create_dir(&cowboy).unwrap();
        assert_eq!(choose(), cowboy);
        std::fs::create_dir(&matrix).unwrap();
        assert_eq!(
            choose(),
            cowboy,
            "an unowned Matrix directory must not replace Cowboy state"
        );
        std::fs::write(matrix.join("service-id"), "fixture").unwrap();
        assert_eq!(choose(), matrix);
    }

    #[test]
    fn socket_defaults_keep_legacy_live_or_temporarily_unbound_paths() {
        let root = tempfile::tempdir().unwrap();
        let matrix = root.path().join("matrix/m.sock");
        let cowboy = root.path().join("cowboy/c.sock");
        let choose = || runtime_socket(matrix.clone(), cowboy.clone());
        assert_eq!(choose(), matrix);
        std::fs::create_dir(cowboy.parent().unwrap()).unwrap();
        assert_eq!(choose(), cowboy);
        std::fs::create_dir(matrix.parent().unwrap()).unwrap();
        std::fs::write(&cowboy, "").unwrap();
        assert_eq!(choose(), cowboy);
        std::fs::write(&matrix, "").unwrap();
        assert_eq!(choose(), matrix);
    }

    #[test]
    fn config_file_resolution_keeps_both_legacy_and_canonical_names() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        std::fs::create_dir(&config).unwrap();
        for (scope, name) in [
            (super::super::Scope::Service, "service"),
            (super::super::Scope::Device, "device"),
        ] {
            let matrix = config.join(format!("matrix-{name}.toml"));
            let cowboy = config.join(format!("cowboy-{name}.toml"));
            assert_eq!(scope.path_in(root.path()), matrix);
            std::fs::write(&cowboy, "").unwrap();
            assert_eq!(scope.path_in(root.path()), cowboy);
            std::fs::write(&matrix, "").unwrap();
            assert_eq!(scope.path_in(root.path()), matrix);
        }
    }
}
