//! Owner-persisted Skill configuration. Config is priority guidance, never an
//! admission grant. The absent review group is the legacy-Tools cutover bit.
use super::Preferences;
#[cfg(test)]
use crate::store::observed_sql as sql;
use cowboy_provider_sdk::CodexDelegationConfig;
use matrix_wire::delegation_goal::MAX_GOAL_TOKEN_BUDGET;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

// The storage crate cannot depend on the root crate. Compile the same static
// source here so the write gate measures exactly the public load envelope.
#[path = "../../../../../src/cowboy_skills_catalog.rs"]
pub mod catalog;

pub const SKILLS_SCOPE: &str = "skills";
pub const PROVIDERS: &[&str] = &["codex", "claude-code", "antigravity"];
pub const EFFORTS: &[&str] = &["default", "low", "medium", "high", "xhigh", "max"];
pub const AVAILABILITY_FALLBACKS: &[&str] = &["switch_executor_then_planner", "planner", "stop"];
pub const POST_DELIVERY_REVIEWS: &[&str] = &["off", "routine", "high_risk"];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub provider: String,
    pub family: String,
    pub effort: String,
}

impl Candidate {
    pub fn matches(&self, provider: &str, family: &str, effort: &str) -> bool {
        self.provider == provider
            && self.family == family
            && (self.effort == "*" || self.effort == effort)
    }
}

#[derive(Clone, Copy)]
enum Purpose {
    Review,
    Analysis,
    Delegation,
}

fn families(purpose: Purpose, provider: &str) -> &'static [&'static str] {
    match (purpose, provider) {
        (Purpose::Analysis, "codex") => &["sol", "astra", "luna"],
        (_, "codex") => &["sol", "astra"],
        (Purpose::Review, "claude-code") => &["opus", "fable"],
        (_, "claude-code") => &["opus", "fable", "sonnet"],
        (Purpose::Review, "antigravity") => {
            &["gemini-neon", "gemini-helium", "gemini-hydrogen", "opus"]
        }
        (_, "antigravity") => &[
            "gemini-neon",
            "gemini-helium",
            "gemini-hydrogen",
            "opus",
            "sonnet",
        ],
        _ => &[],
    }
}

/// One vocabulary drives both the editor and write validation.
pub fn choices() -> Value {
    let map = |purpose| {
        PROVIDERS
            .iter()
            .map(|&p| (p, families(purpose, p)))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    json!({
        "providers":PROVIDERS, "efforts":EFFORTS,
        "families":{"review":map(Purpose::Review),"analysis":map(Purpose::Analysis),"delegation":map(Purpose::Delegation)},
        "availability_fallback":AVAILABILITY_FALLBACKS,
        "post_delivery_review":POST_DELIVERY_REVIEWS,
    })
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewTiers {
    pub routine: Vec<Candidate>,
    pub high: Vec<Candidate>,
    pub design: Vec<Candidate>,
    pub analysis: Vec<Candidate>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QuotaConserveTiers {
    pub routine: Vec<Candidate>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewRounds {
    pub high_max: u8,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewSkillConfig {
    pub tiers: ReviewTiers,
    pub quota_conserve_threshold_percent: u8,
    pub quota_conserve_tiers: QuotaConserveTiers,
    pub avoid_same_family: bool,
    pub explicit_only: Vec<Candidate>,
    pub availability_fallback_order: Vec<String>,
    pub rounds: ReviewRounds,
    pub default_skip_categories: Vec<String>,
    pub default_high_risk_areas: Vec<String>,
}

fn candidate(provider: &str, family: &str, effort: &str) -> Candidate {
    Candidate {
        provider: provider.into(),
        family: family.into(),
        effort: effort.into(),
    }
}

impl Default for ReviewSkillConfig {
    fn default() -> Self {
        let c = candidate;
        // Codex runs only GPT-6.3-Astra: medium even for high-risk
        // reviews. Only the critical resolver row defaults to high.
        let high = vec![
            c("codex", "astra", "medium"),
            c("claude-code", "opus", "max"),
            c("antigravity", "gemini-neon", "xhigh"),
        ];
        Self {
            tiers: ReviewTiers {
                routine: vec![
                    c("codex", "astra", "medium"),
                    c("claude-code", "opus", "high"),
                    c("antigravity", "gemini-neon", "high"),
                ],
                high: high.clone(),
                design: high,
                analysis: vec![
                    c("codex", "astra", "medium"),
                    c("claude-code", "sonnet", "medium"),
                    c("antigravity", "gemini-helium", "high"),
                ],
            },
            quota_conserve_threshold_percent: 20,
            quota_conserve_tiers: QuotaConserveTiers {
                routine: vec![
                    c("codex", "astra", "medium"),
                    c("claude-code", "opus", "default"),
                    c("antigravity", "gemini-helium", "high"),
                ],
            },
            avoid_same_family: false,
            explicit_only: vec![
                c("codex", "astra", "xhigh"),
                c("codex", "astra", "max"),
                c("claude-code", "fable", "*"),
            ],
            availability_fallback_order: strings(&["antigravity", "claude-code", "codex"]),
            rounds: ReviewRounds { high_max: 3 },
            default_skip_categories: strings(&[
                "docs",
                "copy_or_minor_ui",
                "test_only",
                "exploratory",
            ]),
            default_high_risk_areas: strings(&[
                "networking_routing",
                "deploy_activation_rollback",
                "auth_access_credentials",
                "schema_storage_migrations",
                "destructive_deletion",
            ]),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Executors {
    pub simple: Vec<Candidate>,
    pub standard: Vec<Candidate>,
    pub complex: Vec<Candidate>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DelegationSkillConfig {
    pub executors: Executors,
    pub explicit_only: Vec<Candidate>,
    pub keep_in_planner: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
    pub quota_min_remaining_percent: u8,
    pub default_max_parallel: u8,
    pub availability_fallback: String,
    pub post_delivery_review: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex: Option<CodexDelegationConfig>,
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

impl Default for DelegationSkillConfig {
    fn default() -> Self {
        let c = candidate;
        Self {
            executors: Executors {
                // Complexity is not risk: Codex reaches high only through a
                // declared critical class, never through complexity.
                simple: vec![c("codex", "astra", "medium")],
                standard: vec![
                    c("codex", "astra", "medium"),
                    c("antigravity", "gemini-neon", "high"),
                ],
                complex: vec![
                    c("codex", "astra", "medium"),
                    c("antigravity", "gemini-neon", "xhigh"),
                ],
            },
            explicit_only: vec![
                c("codex", "astra", "xhigh"),
                c("codex", "astra", "max"),
                c("claude-code", "fable", "*"),
            ],
            keep: vec![],
            keep_in_planner: strings(&[
                "visual_ui_ux_design",
                "product_and_scope_decisions",
                "human_in_loop_approvals_or_logins",
                "final_integration_and_acceptance",
            ]),
            quota_min_remaining_percent: 1,
            default_max_parallel: 3,
            availability_fallback: "switch_executor_then_planner".into(),
            post_delivery_review: "off".into(),
            codex: None,
        }
    }
}

fn unique<T: Eq + std::hash::Hash>(items: &[T], max: usize) -> bool {
    items.len() <= max && items.iter().collect::<HashSet<_>>().len() == items.len()
}

fn valid_candidates(items: &[Candidate], purpose: Purpose, exclusions: bool) -> bool {
    unique(items, if exclusions { 8 } else { 6 })
        && items.iter().all(|c| {
            families(purpose, &c.provider).contains(&c.family.as_str())
                && (EFFORTS.contains(&c.effort.as_str()) || exclusions && c.effort == "*")
        })
}

fn valid_tier(items: &[Candidate], purpose: Purpose, excluded: &[Candidate]) -> bool {
    valid_candidates(items, purpose, false)
        && items.iter().all(|c| {
            !excluded
                .iter()
                .any(|e| e.matches(&c.provider, &c.family, &c.effort))
        })
}

fn valid_slugs(items: &[String]) -> bool {
    unique(items, 12)
        && items.iter().all(|s| {
            !s.is_empty()
                && s.len() <= 36
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        })
}

impl ReviewSkillConfig {
    fn valid(&self) -> bool {
        valid_candidates(&self.explicit_only, Purpose::Analysis, true)
            && [
                &self.tiers.routine,
                &self.tiers.high,
                &self.tiers.design,
                &self.quota_conserve_tiers.routine,
            ]
            .into_iter()
            .all(|tier| valid_tier(tier, Purpose::Review, &self.explicit_only))
            && valid_tier(&self.tiers.analysis, Purpose::Analysis, &self.explicit_only)
            && self.quota_conserve_threshold_percent <= 100
            && unique(&self.availability_fallback_order, 6)
            && self
                .availability_fallback_order
                .iter()
                .all(|p| PROVIDERS.contains(&p.as_str()))
            && (1..=3).contains(&self.rounds.high_max)
            && valid_slugs(&self.default_skip_categories)
            && valid_slugs(&self.default_high_risk_areas)
    }
}

fn valid_preset_part(part: &str) -> bool {
    (1..=64).contains(&part.len())
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl DelegationSkillConfig {
    fn valid(&self) -> bool {
        valid_candidates(&self.explicit_only, Purpose::Delegation, true)
            && [
                &self.executors.simple,
                &self.executors.standard,
                &self.executors.complex,
            ]
            .into_iter()
            .all(|tier| valid_tier(tier, Purpose::Delegation, &self.explicit_only))
            && unique(&self.keep, 12)
            && self.keep.iter().all(|s| {
                s.split_once('/').is_some_and(|(provider, preset)| {
                    valid_preset_part(provider) && valid_preset_part(preset)
                })
            })
            && valid_slugs(&self.keep_in_planner)
            && self.quota_min_remaining_percent <= 100
            && (1..=12).contains(&self.default_max_parallel)
            && AVAILABILITY_FALLBACKS.contains(&self.availability_fallback.as_str())
            && POST_DELIVERY_REVIEWS.contains(&self.post_delivery_review.as_str())
            && self
                .codex
                .as_ref()
                .is_none_or(|config| config.validate(MAX_GOAL_TOKEN_BUDGET).is_ok())
    }
}

/// Immutable built-in guidance; never part of the persisted preference envelope.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct PerfSkillConfig {
    pub default_window: &'static str,
    pub default_surface: &'static str,
    pub include_lab_checks: bool,
}

impl Default for PerfSkillConfig {
    fn default() -> Self {
        Self {
            default_window: "24h",
            default_surface: "all",
            include_lab_checks: true,
        }
    }
}

/// Immutable built-in upgrade guidance; never persisted in the skills envelope.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct UpgradeSkillConfig {
    pub default_mode: &'static str,
    pub canary_strategy: &'static str,
    pub preserve_busy_workers: bool,
    pub include_session_drift: bool,
}

impl Default for UpgradeSkillConfig {
    fn default() -> Self {
        Self {
            default_mode: "dry_run_first",
            canary_strategy: "controller_host_first_then_registry",
            preserve_busy_workers: true,
            include_session_drift: true,
        }
    }
}

pub fn defaults() -> Value {
    json!({"review":ReviewSkillConfig::default(),"delegation":DelegationSkillConfig::default(),"perf":PerfSkillConfig::default(),"upgrade":UpgradeSkillConfig::default()})
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillsPreferences {
    pub revision: i64,
    pub review: Option<ReviewSkillConfig>,
    pub delegation: Option<DelegationSkillConfig>,
}

impl SkillsPreferences {
    /// Reject corrupt groups, including persisted nulls, rather than
    /// accidentally treating a corrupt review group as legacy Tools.
    pub fn decode(prefs: &Preferences) -> anyhow::Result<Self> {
        anyhow::ensure!(
            prefs.scope == SKILLS_SCOPE && prefs.revision >= 0,
            "invalid skills preferences envelope"
        );
        let fields = prefs
            .values
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("invalid skills preferences values"))?;
        let mut result = Self {
            revision: prefs.revision,
            ..Default::default()
        };
        for (group, value) in fields {
            match group.as_str() {
                "review" => {
                    let config: ReviewSkillConfig = serde_json::from_value(value.clone())?;
                    anyhow::ensure!(config.valid(), "invalid review configuration");
                    result.review = Some(config);
                }
                "delegation" => {
                    let config: DelegationSkillConfig = serde_json::from_value(value.clone())?;
                    anyhow::ensure!(config.valid(), "invalid delegation configuration");
                    result.delegation = Some(config);
                }
                _ => anyhow::bail!("unknown skills preference group"),
            }
        }
        anyhow::ensure!(
            result.within_budget(),
            "skills configuration exceeds encoded load budget"
        );
        Ok(result)
    }

    pub fn migrated(&self, group: &str) -> Option<bool> {
        match group {
            "review" => Some(self.review.is_some()),
            "delegation" => Some(self.delegation.is_some()),
            "perf" | "upgrade" => Some(true),
            _ => None,
        }
    }

    pub fn config(&self, group: &str) -> Option<Value> {
        match group {
            "review" => Some(json!(self.review.clone().unwrap_or_default())),
            "delegation" => Some(json!(self.delegation.clone().unwrap_or_default())),
            "perf" => Some(json!(PerfSkillConfig::default())),
            "upgrade" => Some(json!(UpgradeSkillConfig::default())),
            _ => None,
        }
    }

    pub fn config_view(&self, group: &str) -> Option<Value> {
        let migrated = self.migrated(group)?;
        let mut view = json!({"group":group,"revision":self.revision,"migrated":migrated,
            "routing_source":catalog::routing_source(group,migrated),"config":self.config(group)?});
        if matches!(group, "perf" | "upgrade") {
            view["read_only"] = json!(true);
        }
        Some(view)
    }

    pub fn load(&self, skill: &catalog::Skill) -> Value {
        skill.load(
            self.revision,
            self.migrated(skill.config_group).expect("built-in group"),
            &self.config(skill.config_group).expect("built-in group"),
        )
    }

    fn within_budget(&self) -> bool {
        catalog::SKILLS
            .iter()
            .all(|skill| catalog::fits_load_budget(&self.load(skill)))
    }

    fn persisted_values(&self) -> Value {
        let mut fields = serde_json::Map::new();
        if let Some(review) = &self.review {
            fields.insert("review".into(), json!(review));
        }
        if let Some(delegation) = &self.delegation {
            fields.insert("delegation".into(), json!(delegation));
        }
        Value::Object(fields)
    }
}

/// Reject invalid patch shape before opening the writer's state. Full groups
/// replace atomically, null is the canonical reset operation.
pub(super) fn valid_patch(changes: &Value) -> bool {
    changes.as_object().is_some_and(|fields| {
        !fields.is_empty()
            && fields.iter().all(|(group, value)| match group.as_str() {
                "review" => {
                    value.is_null()
                        || serde_json::from_value::<ReviewSkillConfig>(value.clone())
                            .is_ok_and(|c| c.valid())
                }
                "delegation" => {
                    value.is_null()
                        || serde_json::from_value::<DelegationSkillConfig>(value.clone())
                            .is_ok_and(|c| c.valid())
                }
                _ => false,
            })
    })
}

/// Called with the owner's CAS writer lock held and before committing any
/// receipt. Verify the complete prospective document including the next
/// revision (not simply the raw group's or Markdown's byte length).
pub(super) fn patch(prefs: &Preferences, changes: &Value) -> Result<Value, &'static str> {
    let mut next = SkillsPreferences::decode(prefs).map_err(|_| "preferences_unavailable")?;
    next.revision = next
        .revision
        .checked_add(1)
        .ok_or("preferences_unavailable")?;
    if let Some(value) = changes.get("review") {
        next.review = Some(if value.is_null() {
            ReviewSkillConfig::default()
        } else {
            serde_json::from_value(value.clone()).map_err(|_| "invalid_preferences")?
        });
    }
    if let Some(value) = changes.get("delegation") {
        next.delegation = if value.is_null() {
            None
        } else {
            Some(serde_json::from_value(value.clone()).map_err(|_| "invalid_preferences")?)
        };
    }
    if !next.within_budget() {
        return Err("invalid_preferences");
    }
    Ok(next.persisted_values())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::store::{
        StorageBackend, Store,
        preferences::{PreferenceChange, PreferenceResult},
    };

    fn writable_defaults() -> Value {
        let mut values = defaults();
        values.as_object_mut().unwrap().remove("perf");
        values.as_object_mut().unwrap().remove("upgrade");
        values
    }

    #[test]
    fn perf_is_read_only_and_never_persisted() {
        let prefs = sample();
        let decoded = SkillsPreferences::decode(&prefs).unwrap();
        let expected =
            json!({"default_window":"24h","default_surface":"all","include_lab_checks":true});
        assert_eq!(defaults()["perf"], expected);
        assert_eq!(
            decoded.config_view("perf").unwrap(),
            json!({
                "group":"perf","revision":i64::MAX,"migrated":true,"routing_source":"skills",
                "read_only":true,"config":expected
            })
        );
        assert_eq!(decoded.persisted_values(), prefs.values);
        assert!(!valid_patch(&json!({"perf":expected})));
        assert!(!valid_patch(&json!({"perf":null})));
        assert!(
            SkillsPreferences::decode(&Preferences {
                values: defaults(),
                ..prefs
            })
            .is_err()
        );
    }

    #[test]
    fn upgrade_is_read_only_and_never_persisted() {
        let prefs = sample();
        let decoded = SkillsPreferences::decode(&prefs).unwrap();
        let expected = json!({
            "default_mode":"dry_run_first",
            "canary_strategy":"controller_host_first_then_registry",
            "preserve_busy_workers":true,"include_session_drift":true
        });
        assert_eq!(defaults()["upgrade"], expected);
        assert_eq!(
            decoded.config_view("upgrade").unwrap(),
            json!({
                "group":"upgrade","revision":i64::MAX,"migrated":true,"routing_source":"skills",
                "read_only":true,"config":expected
            })
        );
        assert_eq!(decoded.persisted_values(), prefs.values);
        for value in [expected, Value::Null] {
            assert!(!valid_patch(&json!({"upgrade":value})));
            assert!(
                SkillsPreferences::decode(&Preferences {
                    values: json!({"upgrade":value}),
                    ..prefs.clone()
                })
                .is_err()
            );
        }
        let skill = catalog::by_id("upgrade").unwrap();
        assert!(skill.skill_md.len() <= 5632);
        let load = decoded.load(skill);
        assert!(catalog::fits_load_budget(&load));
        assert!(serde_json::to_vec(&load).unwrap().len() < 11 * 1024);
    }

    fn sample() -> Preferences {
        Preferences {
            scope: SKILLS_SCOPE.into(),
            revision: i64::MAX,
            values: writable_defaults(),
        }
    }

    #[test]
    fn delegation_keep_is_bounded_unique_and_backwards_compatible() {
        let mut config: DelegationSkillConfig =
            serde_json::from_value(defaults()["delegation"].clone()).unwrap();
        assert!(config.keep.is_empty());
        config.keep = vec!["codex/sol-6-2-max".into()];
        assert!(config.valid());
        config.keep.push(config.keep[0].clone());
        assert!(!config.valid());
        config.keep = vec!["missing-slash".into()];
        assert!(!config.valid());
        config.keep = (0..13).map(|i| format!("codex/preset-{i}")).collect();
        assert!(!config.valid());
    }

    #[test]
    fn delegation_codex_defaults_are_optional_and_closed() {
        let defaults = writable_defaults();
        assert!(defaults["delegation"].get("codex").is_none());
        let mut config = defaults.clone();
        config["delegation"]["codex"] = json!({
            "memory_recall": true,
            "web_search": "cached",
            "fast_mode": true,
            "service_tier": "fast",
            "goal_token_budget": MAX_GOAL_TOKEN_BUDGET
        });
        assert!(valid_patch(&config));
        let decoded = SkillsPreferences::decode(&Preferences {
            values: config.clone(),
            ..sample()
        })
        .unwrap();
        assert_eq!(decoded.config("delegation").unwrap(), config["delegation"]);
        for invalid in [
            json!({"raw_args": ["-c", "arbitrary=true"]}),
            json!({"memory_recall": "true"}),
            json!({"web_search": "unknown"}),
            json!({"fast_mode": true, "service_tier": "flex"}),
            json!({"goal_token_budget": 0}),
            json!({"goal_token_budget": MAX_GOAL_TOKEN_BUDGET + 1}),
        ] {
            config["delegation"]["codex"] = invalid.clone();
            assert!(!valid_patch(&config), "{invalid}");
            assert!(
                SkillsPreferences::decode(&Preferences {
                    values: config.clone(),
                    ..sample()
                })
                .is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn default_and_worst_case_encoded_loads_fit() {
        assert!(valid_patch(&writable_defaults()));
        let mut prefs = sample();
        let mut review = ReviewSkillConfig::default();
        let mut delegation = DelegationSkillConfig::default();
        // Largest identifiers/efforts in each vocabulary; all bounded lists
        // filled, no duplicate rows or overlap with auto exclusions.
        let rows = |family: &str| {
            EFFORTS
                .iter()
                .map(|effort| candidate("antigravity", family, effort))
                .collect::<Vec<_>>()
        };
        review.tiers.routine = rows("gemini-hydrogen");
        review.tiers.high = review.tiers.routine.clone();
        review.tiers.design = review.tiers.routine.clone();
        review.tiers.analysis = review.tiers.routine.clone();
        review.quota_conserve_tiers.routine = review.tiers.routine.clone();
        review.explicit_only = rows("gemini-neon");
        review
            .explicit_only
            .push(candidate("antigravity", "opus", "xhigh"));
        review
            .explicit_only
            .push(candidate("antigravity", "sonnet", "xhigh"));
        let slugs = || (0..12).map(|i| format!("{i:0>36}")).collect::<Vec<_>>();
        review.default_skip_categories = slugs();
        review.default_high_risk_areas = slugs();
        delegation.executors.simple = rows("gemini-hydrogen");
        delegation.executors.standard = delegation.executors.simple.clone();
        delegation.executors.complex = delegation.executors.simple.clone();
        delegation.explicit_only = review.explicit_only.clone();
        delegation.keep_in_planner = slugs();
        delegation.codex = Some(CodexDelegationConfig {
            memory_recall: Some(false),
            web_search: Some(cowboy_provider_sdk::DelegationWebSearch::Disabled),
            fast_mode: Some(false),
            service_tier: Some(cowboy_provider_sdk::DelegationServiceTier::Default),
            goal_token_budget: Some(MAX_GOAL_TOKEN_BUDGET),
        });
        prefs.values = json!({"review":review,"delegation":delegation});
        let decoded = SkillsPreferences::decode(&prefs).unwrap();
        assert!(decoded.within_budget());
        for skill in catalog::SKILLS {
            let encoded = serde_json::to_vec(&decoded.load(skill)).unwrap();
            assert!(encoded.len() <= catalog::MAX_LOAD_BYTES);
        }
        // The write uses the same final response, including the new revision.
        prefs.revision -= 1;
        assert!(patch(&prefs, &prefs.values).is_ok());
    }

    #[test]
    fn purposes_bounds_exclusions_and_unknown_fields_are_strict() {
        let defaults = writable_defaults();
        for (path, value) in [
            (
                "/review/tiers/routine",
                json!([candidate("codex", "luna", "medium")]),
            ),
            (
                "/review/tiers/design",
                json!([candidate("antigravity", "sonnet", "high")]),
            ),
            (
                "/review/tiers/analysis",
                json!([candidate("codex", "sol", "*")]),
            ),
            (
                "/review/tiers/high",
                json!([candidate("claude-code", "fable", "max")]),
            ),
            (
                "/review/tiers/high",
                json!([candidate("codex", "astra", "max")]),
            ),
            (
                "/review/tiers/high",
                json!([
                    candidate("claude-code", "opus", "high"),
                    candidate("claude-code", "opus", "high")
                ]),
            ),
            ("/review/quota_conserve_threshold_percent", json!(101)),
            ("/review/rounds/high_max", json!(4)),
            ("/review/rounds/high_max", json!(0)),
            ("/review/default_skip_categories", json!(["x".repeat(37)])),
            (
                "/review/availability_fallback_order",
                json!(["codex", "codex"]),
            ),
            (
                "/delegation/executors/simple",
                json!([candidate("codex", "luna", "medium")]),
            ),
            ("/delegation/default_max_parallel", json!(13)),
            ("/delegation/availability_fallback", json!("anything")),
        ] {
            let mut input = defaults.clone();
            *input.pointer_mut(path).unwrap() = value;
            assert!(!valid_patch(&input), "{path}");
        }
        let mut unknown = defaults.clone();
        unknown["review"]["rounds"]["routine_max"] = json!(2);
        assert!(!valid_patch(&unknown));
        assert!(!valid_patch(&json!({"owner":"other"})));
        let mut allowed = defaults;
        allowed["delegation"]["default_max_parallel"] = json!(12);
        allowed["review"]["tiers"]["routine"] = json!([candidate("antigravity", "opus", "high")]);
        allowed["review"]["tiers"]["analysis"] = json!([
            candidate("antigravity", "sonnet", "high"),
            candidate("codex", "luna", "low")
        ]);
        allowed["delegation"]["executors"]["simple"] =
            json!([candidate("antigravity", "sonnet", "high")]);
        assert!(valid_patch(&allowed));
    }

    /// Same durable contract on SQLite and PostgreSQL. The rollback shim is
    /// the original, separate preferences scope: other/legacy writes leave
    /// skills bytes and committed receipts alone.
    pub(in crate::store::preferences) async fn persistence_contract(store: &Store) {
        let owner = uuid::Uuid::new_v4().simple().to_string();
        let read = || async {
            store
                .preferences(&owner, SKILLS_SCOPE)
                .await
                .unwrap()
                .unwrap()
        };
        let change = |expected_revision, changes| PreferenceChange {
            scope: SKILLS_SCOPE.into(),
            expected_revision,
            changes,
        };
        let owner_ref = &owner;
        let apply = |operation: &'static str, input| async move {
            store
                .update_preferences(owner_ref, operation, &input)
                .await
                .unwrap()
        };
        let initial = read().await;
        assert_eq!(initial.values, json!({}));
        assert_eq!(
            SkillsPreferences::decode(&initial)
                .unwrap()
                .config_view("review")
                .unwrap()["routing_source"],
            "legacy_tools"
        );
        let delegated = change(0, json!({"delegation":DelegationSkillConfig::default()}));
        let one = apply("delegation", delegated.clone()).await;
        assert!(
            matches!(&one, PreferenceResult::Applied(p) if p.revision==1 && p.values.get("review").is_none())
        );
        let reset = change(1, json!({"review":null,"delegation":null}));
        assert!(matches!(
            apply("reset", reset.clone()).await,
            PreferenceResult::Invalid("step_up_required")
        ));
        assert!(
            matches!(store.approved_preferences_for_test(&owner,"reset",&reset).await.unwrap(), PreferenceResult::Applied(p) if p.revision==2 && p.values==json!({"review":ReviewSkillConfig::default()}))
        );
        assert_eq!(apply("delegation", delegated).await, one);
        let current = read().await;
        assert_eq!(
            SkillsPreferences::decode(&current)
                .unwrap()
                .config_view("review")
                .unwrap()["routing_source"],
            "skills"
        );
        assert_eq!(
            apply("stale", reset).await,
            PreferenceResult::Conflict(current.clone())
        );
        assert!(matches!(
            store
                .update_preferences(
                    &owner,
                    "legacy-about",
                    &PreferenceChange {
                        scope: "about".into(),
                        expected_revision: 0,
                        changes: json!({"usage_order":[]})
                    }
                )
                .await
                .unwrap(),
            PreferenceResult::Applied(_)
        ));
        assert_eq!(read().await, current);
        assert!(
            store
                .preferences("unrelated-owner", SKILLS_SCOPE)
                .await
                .unwrap()
                .unwrap()
                .values
                .as_object()
                .unwrap()
                .is_empty()
        );
        corrupt_preferences_are_unavailable(store, &owner).await;
    }

    async fn corrupt_preferences_are_unavailable(store: &Store, owner: &str) {
        // Corrupt persisted entries are never an absent/default review group.
        let bad = json!({"scope":SKILLS_SCOPE,"revision":3,"values":{"review":null}}).to_string();
        macro_rules! corrupt {
            ($db:expr) => {{
                sql::query(
                    "UPDATE user_preferences SET value=$1 WHERE owner_user_id=$2 AND scope=$3",
                )
                .bind(&bad)
                .bind(owner)
                .bind(SKILLS_SCOPE)
                .execute(&$db.pool)
                .await
                .unwrap();
            }};
        }
        match &store.backend {
            StorageBackend::Sqlite(db) => corrupt!(db),
            StorageBackend::Postgres(db) => corrupt!(db),
        }
        assert!(store.preferences(owner, SKILLS_SCOPE).await.is_err());
        assert_eq!(
            store
                .update_preferences(
                    owner,
                    "corrupt",
                    &PreferenceChange {
                        scope: SKILLS_SCOPE.into(),
                        expected_revision: 3,
                        changes: json!({"review":null})
                    }
                )
                .await
                .unwrap(),
            PreferenceResult::Invalid("preferences_unavailable")
        );
        assert!(
            store
                .preference_receipt(owner, "corrupt")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn sqlite_skills_preferences_contract() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        persistence_contract(&store).await;
        // A normal persisted reset survives reopening a disk-backed store.
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("skills.sqlite").display()
        );
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .approved_preferences_for_test(
                "abababababababababababababababab",
                "reset",
                &PreferenceChange {
                    scope: SKILLS_SCOPE.into(),
                    expected_revision: 0,
                    changes: json!({"review":null}),
                },
            )
            .await
            .unwrap();
        drop(store);
        let reopened = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        let prefs = reopened
            .preferences("abababababababababababababababab", SKILLS_SCOPE)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(prefs.values, json!({"review":ReviewSkillConfig::default()}));
        assert_eq!(
            reopened
                .preference_receipt("abababababababababababababababab", "reset")
                .await
                .unwrap(),
            Some(prefs)
        );
    }
}
