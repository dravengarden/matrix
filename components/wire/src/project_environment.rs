//! What a project asks of its execution environment.
//!
//! The same record is the body of a stored `project-environments` document and
//! the Controller's selection for a new keeper. It is complete: a field left
//! out means its default. The Machine resolves it and applies its own ceiling.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    #[default]
    Standard,
    HeavyBuild,
}

impl Profile {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::HeavyBuild => "heavy-build",
        }
    }

    /// What the profile asks for.
    #[must_use]
    pub const fn limits(self) -> Limits {
        Limits {
            memory_mib: match self {
                Self::Standard => 24 * 1024,
                Self::HeavyBuild => 40 * 1024,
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
        }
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
            r#"{"project":"m","profile":"host-admin"}"#,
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
    fn debug_output_names_variables_without_values() {
        let text = format!(
            "{:?}",
            read(r#"{"project":"m","env":{"RUST_LOG":"private-value"}}"#)
        );
        assert!(text.contains("RUST_LOG") && !text.contains("private-value"));
    }
}
