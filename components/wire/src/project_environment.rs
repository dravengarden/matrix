//! What a project asks of its execution environment.
//!
//! The same record is the body of a stored `project-environments` document and
//! the Controller's selection for a new keeper. It is complete: a field left
//! out means its default. The Machine resolves it and applies its own ceiling.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Memory an execution unit always keeps for its keeper and executor.
pub const RESERVE_MIB: u64 = 1024;
/// Tasks an execution unit always keeps for its keeper and executor.
const RESERVE_TASKS: u64 = 256;
pub const MIN_MEMORY_MIB: u64 = 1024;
pub const MIN_CPU_WEIGHT: u64 = 10;
pub const MIN_TASKS: u64 = 128;
/// Beyond any host; a Machine lowers a request to what it has.
pub const MAX_MEMORY_MIB: u64 = 1024 * 1024;
pub const MAX_CPU_WEIGHT: u64 = 10_000;
pub const MAX_TASKS: u64 = 4_194_304;
/// Names and paths one document may list.
pub const MAX_ACCESS: usize = 16;
pub const MAX_WRITE: usize = 16;
const MAX_WRITE_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    #[default]
    Standard,
    HeavyBuild,
    /// No isolation: everything the Machine's own user may do.
    HostAdmin,
}

impl Profile {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::HeavyBuild => "heavy-build",
            Self::HostAdmin => "host-admin",
        }
    }

    /// What the profile asks for.
    #[must_use]
    pub const fn limits(self) -> Limits {
        Limits {
            memory_mib: match self {
                Self::Standard => 24 * 1024,
                Self::HeavyBuild | Self::HostAdmin => 40 * 1024,
            },
            cpu_weight: 100,
            tasks_max: 32_768,
        }
    }
}

/// Where a project's tools come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolchainChoice {
    /// The worktree's own flake when it has one, else the host.
    #[default]
    Auto,
    Host,
}

impl ToolchainChoice {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Host => "host",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub memory_mib: u64,
    pub cpu_weight: u64,
    pub tasks_max: u64,
}

impl Limits {
    /// Refuse a limit too small to run basic commands, or beyond any host.
    ///
    /// # Errors
    /// Names the offending field.
    pub fn validate(&self) -> Result<(), Refused> {
        for (field, value, least, most) in [
            (
                "resources.memory_mib",
                self.memory_mib,
                MIN_MEMORY_MIB,
                MAX_MEMORY_MIB,
            ),
            (
                "resources.cpu_weight",
                self.cpu_weight,
                MIN_CPU_WEIGHT,
                MAX_CPU_WEIGHT,
            ),
            ("resources.tasks_max", self.tasks_max, MIN_TASKS, MAX_TASKS),
        ] {
            if !(least..=most).contains(&value) {
                return Err(Refused::new(
                    field,
                    format!("must be from {least} to {most}"),
                ));
            }
        }
        Ok(())
    }

    /// These limits inside a unit that allows `memory_mib` and `tasks`
    /// (`None` is unlimited); `None` when the unit has no room for the
    /// reserve and a usable workload.
    #[must_use]
    pub fn within(self, unit_memory_mib: Option<u64>, unit_tasks: Option<u64>) -> Option<Self> {
        let room = |limit: Option<u64>, reserve: u64| {
            limit.map_or(u64::MAX, |limit| limit.saturating_sub(reserve))
        };
        let limits = Self {
            memory_mib: self.memory_mib.min(room(unit_memory_mib, RESERVE_MIB)),
            tasks_max: self.tasks_max.min(room(unit_tasks, RESERVE_TASKS)),
            ..self
        };
        limits.validate().is_ok().then_some(limits)
    }

    /// Whether no limit is above `other`'s.
    #[must_use]
    pub fn at_most(&self, other: &Self) -> bool {
        self.memory_mib <= other.memory_mib
            && self.cpu_weight <= other.cpu_weight
            && self.tasks_max <= other.tasks_max
    }
}

/// Limits that replace the profile's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LimitOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_weight: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tasks_max: Option<u64>,
}

impl LimitOverrides {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// The exact project identity, the same as its workspace ID.
    pub project: String,
    #[serde(default)]
    pub profile: Profile,
    #[serde(default)]
    pub toolchain: ToolchainChoice,
    #[serde(default, skip_serializing_if = "LimitOverrides::is_empty")]
    pub resources: LimitOverrides,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Access beyond an isolated session's, by the names the Machine defines.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub access: BTreeSet<String>,
    /// Further directories an isolated session may change.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub write: BTreeSet<String>,
}

/// Values of variables are never logged.
impl std::fmt::Debug for Selection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selection")
            .field("project", &self.project)
            .field("profile", &self.profile)
            .field("toolchain", &self.toolchain)
            .field("resources", &self.resources)
            .field("env", &self.env.keys().collect::<Vec<_>>())
            .field("access", &self.access)
            .field("write", &self.write)
            .finish()
    }
}

impl Selection {
    /// What a project without a document gets.
    #[must_use]
    pub fn default_for(project: &str) -> Self {
        Self {
            project: project.to_owned(),
            profile: Profile::default(),
            toolchain: ToolchainChoice::default(),
            resources: LimitOverrides::default(),
            env: BTreeMap::new(),
            access: BTreeSet::new(),
            write: BTreeSet::new(),
        }
    }

    /// Whether only a reader of `host-admin`, `access` and `write` reads this.
    #[must_use]
    pub fn sets_access(&self) -> bool {
        self.profile == Profile::HostAdmin || !self.access.is_empty() || !self.write.is_empty()
    }

    /// Check the shape of `access` and `write`. Which names and places exist is
    /// the Machine's to decide.
    ///
    /// # Errors
    /// Names the offending field.
    pub fn validate_access(&self) -> Result<(), Refused> {
        let name = |name: &String| {
            (1..=32).contains(&name.len())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        };
        if self.access.len() > MAX_ACCESS || !self.access.iter().all(name) {
            return Err(Refused::new(
                "access",
                format!("must be at most {MAX_ACCESS} names such as `cloudflare`"),
            ));
        }
        let path = |path: &String| {
            path.len() <= MAX_WRITE_BYTES
                && !path.chars().any(char::is_control)
                && path.strip_prefix('/').is_some_and(|rest| {
                    rest.split('/').all(|part| !matches!(part, "" | "." | ".."))
                })
        };
        if self.write.len() > MAX_WRITE || !self.write.iter().all(path) {
            return Err(Refused::new(
                "write",
                format!("must be at most {MAX_WRITE} absolute paths without `.` or `..`"),
            ));
        }
        Ok(())
    }

    /// The profile's limits with the overrides in place.
    #[must_use]
    pub fn limits(&self) -> Limits {
        let profile = self.profile.limits();
        Limits {
            memory_mib: self.resources.memory_mib.unwrap_or(profile.memory_mib),
            cpu_weight: self.resources.cpu_weight.unwrap_or(profile.cpu_weight),
            tasks_max: self.resources.tasks_max.unwrap_or(profile.tasks_max),
        }
    }

    /// Fields whose effective value differs from a project without a document.
    #[must_use]
    pub fn overridden(&self) -> Vec<String> {
        let default = Self::default_for(&self.project);
        let (own, usual) = (self.limits(), default.limits());
        [
            ("profile", self.profile != default.profile),
            ("toolchain", self.toolchain != default.toolchain),
            ("resources.memory_mib", own.memory_mib != usual.memory_mib),
            ("resources.cpu_weight", own.cpu_weight != usual.cpu_weight),
            ("resources.tasks_max", own.tasks_max != usual.tasks_max),
            ("access", !self.access.is_empty()),
            ("write", !self.write.is_empty()),
        ]
        .into_iter()
        .filter(|(_, changed)| *changed)
        .map(|(field, _)| field.to_owned())
        .chain(self.env.keys().map(|name| format!("env.{name}")))
        .collect()
    }

    /// Whether replacing `before` with this only lowers limits. Both are
    /// compared complete, so leaving a field out counts as its default.
    #[must_use]
    pub fn only_lowers(&self, before: &Self) -> bool {
        self.project == before.project
            && self.profile == before.profile
            && self.toolchain == before.toolchain
            && self.env == before.env
            && self.access == before.access
            && self.write == before.write
            && self.limits().at_most(&before.limits())
    }
}

/// Which field of a selection is refused, and why. It never carries a value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refused {
    pub field: String,
    pub reason: String,
}

impl Refused {
    #[must_use]
    pub fn new(field: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            reason: reason.into(),
        }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.field, self.reason)
    }
}

impl std::error::Error for Refused {}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(fields: &str) -> Selection {
        serde_json::from_str(fields).unwrap()
    }

    #[test]
    fn a_left_out_field_means_its_default() {
        let short = read(r#"{"project":"matrix"}"#);
        assert_eq!(short, Selection::default_for("matrix"));
        assert!(short.overridden().is_empty());
        // Writing a default out changes nothing.
        let long = read(
            r#"{"project":"matrix","profile":"standard","toolchain":"auto",
                "resources":{"memory_mib":24576,"cpu_weight":100,"tasks_max":32768},"env":{}}"#,
        );
        assert!(long.overridden().is_empty());
        assert!(long.only_lowers(&short) && short.only_lowers(&long));
        // Leaving a lowered limit out raises it again.
        let low = read(r#"{"project":"matrix","resources":{"memory_mib":8192}}"#);
        assert_eq!(low.overridden(), ["resources.memory_mib"]);
        assert!(low.only_lowers(&short) && !short.only_lowers(&low));
    }

    #[test]
    fn the_document_is_closed() {
        for fields in [
            r#"{}"#,
            r#"{"project":"m","template":"x"}"#,
            r#"{"project":"m","profile":"root"}"#,
            r#"{"project":"m","access":"cloudflare"}"#,
            r#"{"project":"m","toolchain":"nix"}"#,
            r#"{"project":"m","resources":{"memory":1}}"#,
        ] {
            assert!(
                serde_json::from_str::<Selection>(fields).is_err(),
                "{fields}"
            );
        }
    }

    #[test]
    fn access_is_the_owners_to_add_and_to_remove() {
        let plain = read(r#"{"project":"m"}"#);
        for (fields, changed) in [
            (r#"{"project":"m","access":["cloudflare"]}"#, "access"),
            (r#"{"project":"m","write":["/srv/m"]}"#, "write"),
            (r#"{"project":"m","profile":"host-admin"}"#, "profile"),
        ] {
            let more = read(fields);
            assert!(more.sets_access() && !plain.sets_access());
            assert_eq!(more.overridden()[0], changed);
            assert!(!more.only_lowers(&plain) && !plain.only_lowers(&more));
            assert_eq!(read(&serde_json::to_string(&more).unwrap()), more);
        }
        assert_eq!(
            Profile::HostAdmin.limits(),
            Profile::HeavyBuild.limits(),
            "the Machine's own user is not limited further"
        );
    }

    #[test]
    fn access_names_and_write_paths_have_one_shape() {
        let check = |fields: &str| read(fields).validate_access().map_err(|r| r.field);
        check(r#"{"project":"m","access":["apple-release"],"write":["/srv/m/a..b"]}"#).unwrap();
        for access in ["", "Cloudflare", "a/b", "a b"] {
            let fields = format!(r#"{{"project":"m","access":["{access}"]}}"#);
            assert_eq!(check(&fields).unwrap_err(), "access");
        }
        for write in [
            "",
            "/",
            "srv/m",
            "/srv/../etc",
            "/srv//m",
            "/srv/m/",
            "/a\nb",
        ] {
            let fields = serde_json::json!({"project": "m", "write": [write]}).to_string();
            assert_eq!(check(&fields).unwrap_err(), "write", "{write}");
        }
        let many: Vec<String> = (0..=MAX_WRITE).map(|n| format!("/srv/{n}")).collect();
        let fields = serde_json::json!({"project": "m", "write": many}).to_string();
        assert_eq!(check(&fields).unwrap_err(), "write");
    }

    #[test]
    fn debug_output_names_variables_without_values() {
        let text = format!(
            "{:?}",
            read(r#"{"project":"m","env":{"RUST_LOG":"private-value"}}"#)
        );
        assert!(text.contains("RUST_LOG") && !text.contains("private-value"));
    }
}
