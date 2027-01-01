//! Names and paths of the transition from Cowboy to Matrix that a
//! configuration file needs. Callers name both variables explicitly: never
//! translate an entire environment (Zion memory has an independent namespace).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Resolve only an implicit default, never redirect an explicitly supplied
/// path. Fresh installations use Matrix; existing Cowboy state remains in
/// place. Treat an unreadable or dangling entry as present so the consumer's
/// normal validation diagnoses it rather than silently starting elsewhere.
pub fn prefer_matrix_path(matrix: PathBuf, cowboy: PathBuf) -> PathBuf {
    let absent = |path: &Path| {
        std::fs::symlink_metadata(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    };
    if absent(&matrix) && !absent(&cowboy) {
        cowboy
    } else {
        matrix
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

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
