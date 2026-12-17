use crate::config::{Reload, Scope};
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bucket {
    B,
    C,
    H,
    S,
    X,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authority {
    Neutral,
    Bounded,
    Sovereign,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Owner,
    Operator,
    Secret,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    Live,
    Restart,
    NextExecution,
    StagedMachine,
}
#[derive(Debug)]
pub enum Card {
    Field { kind: &'static str, path: String },
    Unavailable(&'static str),
}
#[derive(Debug)]
pub struct ConfigSurface {
    pub key: String,
    pub value_type: String,
    pub owner: &'static str,
    pub writer: &'static str,
    pub bucket: Bucket,
    pub authority: Authority,
    pub visibility: Visibility,
    pub activation: Activation,
    pub card: Card,
}
use Activation::*;
use Authority::*;
use Bucket::*;
pub type Registry = BTreeMap<String, ConfigSurface>;
pub static REGISTRY: LazyLock<Registry> = LazyLock::new(build);
pub fn lookup(key: &str) -> Option<&'static ConfigSurface> {
    REGISTRY.get(key).or_else(|| {
        let (prefix, id) = key.split_once(':')?;
        if id.is_empty() {
            return None;
        }
        REGISTRY.get(&format!("{prefix}:"))
    })
}
fn entry(
    key: &str,
    ty: &str,
    writer: &'static str,
    bucket: Bucket,
    authority: Authority,
    activation: Activation,
) -> ConfigSurface {
    let visibility = match bucket {
        S => Visibility::Secret,
        H | X => Visibility::Operator,
        C if authority == Sovereign || matches!(writer, "service" | "device") => {
            Visibility::Operator
        }
        _ => Visibility::Owner,
    };
    let card = match bucket {
        S => Card::Unavailable("credential custody"),
        X => Card::Unavailable("internal storage or scoped reader"),
        _ => Card::Field {
            kind: writer,
            path: key.into(),
        },
    };
    ConfigSurface {
        key: key.into(),
        value_type: ty.into(),
        owner: if visibility == Visibility::Owner {
            "user"
        } else {
            writer
        },
        writer,
        bucket,
        authority,
        visibility,
        activation,
        card,
    }
}
fn add(map: &mut Registry, s: ConfigSurface) {
    assert!(!(s.authority == Sovereign && !matches!(s.bucket, C | H)));
    assert!(map.insert(s.key.clone(), s).is_none());
}
fn documents(map: &mut Registry) {
    for (scope, manifest) in [
        (Scope::Service, include_str!("service.txt")),
        (Scope::Device, include_str!("device.txt")),
    ] {
        for key in manifest.lines() {
            let Some(field) = scope.fields().iter().find(|f| f.key == key) else {
                continue;
            };
            let activation = match field.reload {
                Reload::Live => Live,
                Reload::Restart => Restart,
            };
            let (bucket, authority) = if key == "auth.pinned_custody_allowed" {
                (H, Sovereign)
            } else if key.starts_with("accounts.")
                || key.starts_with("auth.")
                || key.starts_with("execution.")
                || key.starts_with("browsers.")
                || key.contains("budget")
                || key.starts_with("usage.")
            {
                (C, Sovereign)
            } else {
                (C, Bounded)
            };
            add(
                map,
                entry(
                    &format!("{}.{key}", scope.as_str()),
                    &format!("{:?}", field.kind),
                    scope.as_str(),
                    bucket,
                    authority,
                    activation,
                ),
            );
        }
    }
}
pub(super) const TABLES: [(&str, &str); 3] = [
    ("postgres", include_str!("postgres.txt")),
    ("sqlite", include_str!("sqlite.txt")),
    ("evals_sqlite", include_str!("evals_sqlite.txt")),
];
fn card_fields(map: &mut Registry) {
    for kind in super::cards::KINDS {
        for (field, ty) in kind.facts {
            add(
                map,
                entry(
                    &format!("card.{}.facts.{field}", kind.name),
                    ty,
                    "projection",
                    C,
                    Neutral,
                    Live,
                ),
            );
        }
    }
}
fn build() -> Registry {
    let mut map = Registry::new();
    documents(&mut map);
    card_fields(&mut map);
    tables(&mut map);
    settings_and_preferences(&mut map);
    core_resources(&mut map);
    p10_resources(&mut map);
    map
}

fn settings_and_preferences(map: &mut Registry) {
    for key in include_str!("settings.txt").lines() {
        let (bucket, authority, activation) = match key {
            "agent_tools:" | "agent_review_effort:" | "agent_turn_budget:" => {
                (B, Bounded, NextExecution)
            }
            k if k.starts_with("cowboy.") => (C, Sovereign, Live),
            "machine_maintenance:" => (C, Bounded, Live),
            _ => (X, Neutral, Live),
        };
        add(
            map,
            entry(key, "setting", "hub", bucket, authority, activation),
        );
    }
    for line in include_str!("preferences.txt").lines() {
        let (scope, key) = line.split_once('.').unwrap();
        let (bucket, authority, activation) = match scope {
            "about" => (B, Neutral, Live),
            "trash" => (B, Bounded, Live),
            "doc_translation" if matches!(key, "machine_id" | "account_id" | "base_url") => {
                (C, Sovereign, NextExecution)
            }
            "skills" if key.starts_with("perf") || key.starts_with("upgrade") => {
                (C, Bounded, NextExecution)
            }
            "skills" | "context_rollover" | "doc_translation" => (B, Bounded, NextExecution),
            _ => (C, Bounded, Live),
        };
        add(
            map,
            entry(line, "preference", scope, bucket, authority, activation),
        );
    }
}

fn core_resources(map: &mut Registry) {
    for (writer, keys, bucket, authority, activation) in [
        (
            "accounts",
            "AccountGrant User_ceiling agent_initiated_use identity_links",
            C,
            Sovereign,
            Live,
        ),
        (
            "placement",
            "project-placement.json project-placement.remote_targets project-placement.agent_mode",
            C,
            Sovereign,
            Live,
        ),
        (
            "host",
            "trusted_machine_tags credential_custody_policy",
            H,
            Sovereign,
            Restart,
        ),
        (
            "custody",
            "credential_material mcp_servers.secret",
            S,
            Neutral,
            Live,
        ),
        ("accounts", "mcp_servers.grant", C, Sovereign, Live),
        (
            "agents",
            "policy_profiles mcp_servers agent_policy_profiles agent_skills agent_mcp_servers resources.revision resources.definition resources.archived agents.bindings agents.mcp_bindings agents.concurrency",
            B,
            Bounded,
            NextExecution,
        ),
        (
            "store",
            "session_agents.policy_snapshot session_agents.policy_digest sessions.required_policy_schema",
            X,
            Neutral,
            NextExecution,
        ),
        (
            "analytics",
            "telemetry turn_cache_facts quota_observation_pools",
            X,
            Neutral,
            Live,
        ),
        (
            "agents",
            "agents.slug agents.alias_of agents.model_override agents.replace",
            C,
            Bounded,
            NextExecution,
        ),
        (
            "routes",
            "routes.class routes.role routes.revision routes.pinned_revisions",
            C,
            Bounded,
            NextExecution,
        ),
        (
            "agents",
            "agents agents.delete agents.name agents.model agents.effort agents.tools agents.skills",
            B,
            Bounded,
            NextExecution,
        ),
        (
            "routes",
            "routes routes.pin_heads routes.agent_ids routes.overlay",
            B,
            Bounded,
            NextExecution,
        ),
        (
            "notifications",
            "automation_notification_prefs.completed automation_notification_prefs.needs_attention automation_notification_prefs.failed",
            B,
            Neutral,
            Live,
        ),
        ("folders", "folder_defaults", C, Bounded, NextExecution),
        (
            "catalog",
            "skills automations overlays",
            C,
            Bounded,
            NextExecution,
        ),
        (
            "appearance",
            "appearance.theme appearance.vim appearance.reading-pad",
            C,
            Neutral,
            Live,
        ),
        ("machine", "projects.json", C, Bounded, StagedMachine),
    ] {
        for key in keys.split_whitespace() {
            add(
                map,
                entry(key, "resource", writer, bucket, authority, activation),
            );
        }
    }
}

fn p10_resources(map: &mut Registry) {
    for (writer, keys) in [
        (
            "placement_profiles",
            "placement-profiles placement-profiles.runtime placement-profiles.execution placement-profiles.descendants",
        ),
        (
            "call_policies",
            "call-policies call-policies.classes call-policies.targets call-policies.tiers call-policies.risks call-policies.efforts call-policies.lineages call-policies.offerings call-policies.max_depth call-policies.design_rounds call-policies.implementation_rounds call-policies.defer_above_used_percent call-policies.remaining_floor_percent call-policies.max_age_seconds",
        ),
        (
            "environment_profiles",
            "environment-profiles environment-profiles.runtime environment-profiles.execution",
        ),
        (
            "project_environments",
            "project-environments project-environments.project project-environments.profile project-environments.toolchain project-environments.resources project-environments.env project-environments.access project-environments.write",
        ),
    ] {
        for key in keys.split_whitespace() {
            add(
                map,
                entry(key, "resource", writer, B, Bounded, NextExecution),
            );
        }
    }
}

fn tables(map: &mut Registry) {
    for (db, manifest) in TABLES {
        for table in manifest.lines() {
            let bucket = if table.contains("secret")
                || table.contains("token")
                || table.contains("passkey")
                || matches!(
                    table,
                    "web_push_subscriptions" | "provider_account_registries" | "user_sessions"
                ) {
                S
            } else {
                X
            };
            add(
                map,
                entry(
                    &format!("table.{db}.{table}"),
                    "relation",
                    "store",
                    bucket,
                    Neutral,
                    Live,
                ),
            );
        }
    }
}
