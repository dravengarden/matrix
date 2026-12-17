//! Which variables a Machine copies into an execution target's closed
//! environment. Kept apart from the launch contract wire types so that the
//! policy can change without touching the retained worker interface.

/// Variables every target environment carries from the Machine when set.
pub const BASE: [&str; 12] = [
    "HOME",
    "USER",
    "LOGNAME",
    "PATH",
    "SHELL",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
];

/// Upper bound on base plus operator-declared target variables.
pub const MAX: usize = 32;

/// Whether a Machine operator may add `name` to target environments, for
/// host tool locations such as a worktree or cache root. Cowboy, Codex and
/// Provider namespaces, credential-shaped names, and loader or shell startup
/// hooks stay closed.
pub fn operator_name_allowed(name: &str) -> bool {
    const RESERVED_PREFIXES: [&str; 11] = [
        "MATRIX_ACP_",
        "COWBOY_",
        "CODEX_",
        "ANTHROPIC_",
        "CLAUDE_",
        "OPENAI_",
        "DEEPSEEK_",
        "GEMINI_",
        "GROK_",
        "LD_",
        "DYLD_",
    ];
    const RESERVED: [&str; 10] = [
        "BASH_ENV",
        "ENV",
        "IFS",
        "PROMPT_COMMAND",
        "SHELLOPTS",
        "NODE_OPTIONS",
        "MATRIX_CALL_CONTEXT",
        "MATRIX_SESSION_EXTENSIONS",
        "MATRIX_FILE_BUFFERS_POLICY",
        "MATRIX_LOGS_DIR",
    ];
    name.len() <= 64
        && name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_uppercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        && !BASE.contains(&name)
        && !RESERVED.contains(&name)
        && !RESERVED_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        && !secret_shaped(name)
}

/// Whether `name` looks like a credential's.
#[must_use]
pub fn secret_shaped(name: &str) -> bool {
    ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD", "_CREDENTIALS"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

/// Set by a build or owned by the host, never by a project.
pub const PROJECT_INTERNAL: &[&str] = &[
    "HOST_PATH",
    // The build platform's linker, refused below with the loader's names.
    "LD_FOR_BUILD",
    "NIX_BUILD_TOP",
    "NIX_ENFORCE_PURITY",
    "NIX_LOG_FD",
    "NIX_STORE",
    "OLDPWD",
    "PWD",
    "SHLVL",
    "TEMP",
    "TEMPDIR",
    "TERM",
    "TMP",
    "TZ",
    "_",
];

/// Whether a project may set `name` for the commands an agent runs.
pub fn project_name_allowed(name: &str) -> bool {
    operator_name_allowed(name) && !name.starts_with("GIT_") && !PROJECT_INTERNAL.contains(&name)
}

/// Variables one project's document may set.
pub const MAX_PROJECT_VARIABLES: usize = 32;
const MAX_PROJECT_VALUE: usize = 4096;

/// Check a project's selection against the target environment policy.
///
/// # Errors
/// Names the offending field, never a value.
pub fn check_selection(
    selection: &crate::project_environment::Selection,
) -> Result<(), crate::project_environment::Refused> {
    use crate::project_environment::Refused;
    let project = &selection.project;
    if project.is_empty()
        || project.len() > 256
        || project.trim() != project
        || project.chars().any(char::is_control)
    {
        return Err(Refused::new("project", "must be one exact project ID"));
    }
    selection.limits().validate()?;
    selection.validate_access()?;
    if selection.env.len() > MAX_PROJECT_VARIABLES {
        return Err(Refused::new(
            "env",
            format!("may set at most {MAX_PROJECT_VARIABLES} variables"),
        ));
    }
    for (name, value) in &selection.env {
        if !project_name_allowed(name) {
            // A refused name may itself be anything: keep it short and plain.
            let shown: String = name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .take(64)
                .collect();
            return Err(Refused::new(
                format!("env.{shown}"),
                "is not a name a project may set",
            ));
        }
        if value.len() > MAX_PROJECT_VALUE || value.chars().any(char::is_control) {
            return Err(Refused::new(
                format!("env.{name}"),
                format!("must be one line of at most {MAX_PROJECT_VALUE} bytes"),
            ));
        }
    }
    Ok(())
}

/// Whether a launch contract may carry `name`.
pub fn allowed(name: &str) -> bool {
    BASE.contains(&name) || operator_name_allowed(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_environment::Selection;

    #[test]
    fn a_refused_selection_names_its_field() {
        let check = |fields: serde_json::Value| {
            check_selection(&serde_json::from_value::<Selection>(fields).unwrap())
                .map_err(|refused| refused.field)
        };
        check(serde_json::json!({"project": "matrix", "env": {"RUST_LOG": "info"}})).unwrap();
        for (fields, field) in [
            (serde_json::json!({"project": ""}), "project"),
            (
                serde_json::json!({"project": "m", "resources": {"memory_mib": 1023}}),
                "resources.memory_mib",
            ),
            (
                serde_json::json!({"project": "m", "resources": {"cpu_weight": 9}}),
                "resources.cpu_weight",
            ),
            (
                serde_json::json!({"project": "m", "resources": {"tasks_max": 127}}),
                "resources.tasks_max",
            ),
            (
                serde_json::json!({"project": "m", "env": {"RUST_LOG": "a\nb"}}),
                "env.RUST_LOG",
            ),
            (
                serde_json::json!({"project": "m", "access": ["A"]}),
                "access",
            ),
            (serde_json::json!({"project": "m", "write": ["m"]}), "write"),
        ] {
            assert_eq!(check(fields).unwrap_err(), field);
        }
        for name in [
            "PATH",
            "HOME",
            "LD_PRELOAD",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CONFIG_DIR",
            "GIT_DIR",
            "TMPDIR",
            "TMP",
            "SOME_TOKEN",
            "BASH_ENV",
        ] {
            let refused = check(serde_json::json!({"project": "m", "env": {name: "x"}}));
            assert_eq!(refused.unwrap_err(), format!("env.{name}"));
        }
    }
}
