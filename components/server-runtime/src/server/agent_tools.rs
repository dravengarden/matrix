//! Cowboy-owned agent tools: defaults per agent kind and per-session
//! overrides. Agent calls are enforced here, at the Controller, before any
//! child is admitted; an agent's instructions can neither enable nor widen
//! them. Settings are UI-edited runtime state in the durable settings table.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{AppState, AuthenticatedProductRequest, session_is_visible};
mod effort_store;
pub use effort_store::previous_group;
pub use effort_store::store_session;

pub const SCHEMA: u16 = 1;
/// Agents a managed call can start and Tools policy can configure. Each must
/// declare the read-only profile.
pub const CALL_TARGETS: [&str; 3] = ["codex", "claude-code", "antigravity"];
/// Agents enabled by default in built-in Tools policies (and Auto fallback
/// widening). Antigravity is opt-in in Tools so Auto never spends a personal
/// Google account silently unless the owner checks it.
pub const DEFAULT_CALL_TARGETS: [&str; 2] = ["codex", "claude-code"];
pub const AUTO: &str = "auto";
/// Agents with split-only keeper execution and proxy-enforced output schemas
/// (Antigravity). Explicit `provider: "antigravity"` calls remain admitted
/// whenever `calls.enabled` is true even if unchecked in Tools; checking
/// Antigravity in Tools also opts it into Auto / default target selection and
/// preset pins.
pub const CONTEXT_ONLY_TARGETS: [&str; 1] = ["antigravity"];

pub fn context_only(agent: &str) -> bool {
    CONTEXT_ONLY_TARGETS.contains(&agent)
}

/// Whether `request` satisfies the technical constraints of a context-only
/// adapter (Antigravity): fresh text context asks, fresh/continued workspace
/// analyses, fresh/continued review/design-review with Cowboy's checked review
/// schema, no leading native slash command, and no image profile calls.
pub fn context_only_request_compatible(
    agent: &str,
    request: &crate::managed_calls::Request,
) -> bool {
    if !context_only(agent) {
        return true;
    }
    use crate::managed_calls::{Conversation, Purpose};
    let context_ask = !request.context.sessions.is_empty()
        && request.purpose == Purpose::Analysis
        && matches!(request.conversation, Conversation::Fresh {})
        && request.output.is_text();
    let workspace = request.context.sessions.is_empty()
        && matches!(
            request.purpose,
            Purpose::Analysis | Purpose::Review | Purpose::DesignReview
        );
    // `agy` has no native schema constraint: its proxy checks only Cowboy's
    // own review schema, so any other structured output is refused here,
    // before a child could be launched on the owner's account.
    // A review is a verdict, so it always carries that checked schema; an
    // analysis answers in text.
    let review = matches!(request.purpose, Purpose::Review | Purpose::DesignReview);
    let output = match &request.output {
        crate::managed_calls::OutputFormat::Text {} => !review,
        crate::managed_calls::OutputFormat::JsonSchema { schema } => {
            review && *schema == crate::managed_calls::review::output_schema()
        }
    };
    // The proxy refuses a prompt `agy` would read as a slash command; refusing
    // it here keeps that refusal from reaching the owner's account.
    // Unicode whitespace and a byte-order mark: a superset of what the
    // proxy's `\s` strips, so admission refuses at least what it would.
    let slash = request
        .prompt()
        .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .starts_with('/');
    output && !slash && (context_ask || workspace)
}

/// The single candidate for an explicit request to a context-only agent, or
/// why the request cannot use that agent. Same-vendor reviews are admitted here
/// like those of Codex and Claude. If the owner configured a Tools target pin for
/// `requested`, its preset/options are inherited.
pub fn choose_context_only(
    policy: &CallsPolicy,
    _caller: &str,
    requested: &str,
    request: &crate::managed_calls::Request,
    _continued: bool,
) -> Result<CallTarget, &'static str> {
    if !context_only_request_compatible(requested, request) {
        return Err("unsupported_capability");
    }
    if !policy.enabled {
        return Err("calls_disabled");
    }
    Ok(policy
        .targets
        .iter()
        .find(|target| target.agent == requested)
        .cloned()
        .unwrap_or_else(|| plain_target(requested)))
}

/// Agents of one family (`claude-code`, `claude-deepseek`; `codex`,
/// `codex-deepseek`) review alike: a call within it is a call to oneself.
///
/// "Self" is a relation to the session's Provider now, never a stored fact:
/// settings name concrete agents, so a fork onto another family keeps what it
/// may call while the agent that counts as itself changes.
pub fn same_family(left: &str, right: &str) -> bool {
    fn family(agent: &str) -> &str {
        ["claude", "codex"]
            .into_iter()
            .find(|family| agent == *family || agent.starts_with(&format!("{family}-")))
            .unwrap_or(agent)
    }
    family(left) == family(right)
}

/// The default call target that is `caller`'s own family. Antigravity has
/// none: like any session's, its own calls stay an explicit Tools choice.
fn own_default(caller: &str) -> Option<&'static str> {
    DEFAULT_CALL_TARGETS
        .into_iter()
        .find(|target| same_family(target, caller))
}

/// The built-in call targets enabled by default for `caller`'s kind: other
/// vendors first, its own family last.
fn callable(caller: &str) -> Vec<&'static str> {
    let mut targets = DEFAULT_CALL_TARGETS.to_vec();
    targets.sort_by_key(|target| same_family(target, caller));
    targets
}

/// Whether a session's frozen call grants still admit `agent` as a configured
/// target. Sessions admitted before the own family was a Tools target hold
/// only its `standard:` grant, which allowed the same calls.
pub(super) fn grants_target(grants: &BTreeSet<String>, agent: &str, caller: &str) -> bool {
    grants.contains(&format!("configured:{agent}"))
        || (same_family(agent, caller) && grants.contains(&format!("standard:{agent}")))
}
const MAX_TARGETS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTools {
    pub schema: u16,
    pub memory: MemoryTools,
    pub calls: CallsPolicy,
}

/// The session's memory backend: its MCP tools and the recall injected before
/// each turn are separate costs, so they are separate switches. Which backend
/// serves them is the runtime Machine's installed `memory_backend` Plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryTools {
    pub tools: bool,
    pub recall: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "CallsPolicyWire")]
pub struct CallsPolicy {
    pub review: ReviewPreferences,
    pub enabled: bool,
    /// Agents this session may call, in Auto's preference order.
    pub targets: Vec<CallTarget>,
    /// `auto` or one of the targets' agents.
    pub default: String,
    pub max_concurrent: u16,
    /// Calls one owner turn may admit. A turn starts at the latest prompt a
    /// person sent to the session; there is no lifetime cap.
    pub max_per_turn: u16,
    /// Image calls may run at all (docs/call-capabilities.md).
    pub images: bool,
    /// Image calls may also use the caller's own family, and its account.
    pub self_images: bool,
    /// False only when a person switched the caller's own family off. Targets
    /// saved before it could be configured never name it, so its absence from
    /// `targets` alone says nothing ([`AgentTools::for_caller`]). Written only
    /// when false: every other document stays readable by a predecessor.
    #[serde(skip_serializing_if = "is_true")]
    pub self_calls: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference.
fn is_true(value: &bool) -> bool {
    *value
}

/// Managed calls (reviews included) one session may run at once by default;
/// each agent kind and session can set its own in Tools.
pub const DEFAULT_MAX_CONCURRENT: u16 = 3;
/// The built-in calls an owner turn may admit: room for a multi-round review
/// workflow and a planned test pass in one turn. It is a runaway guard; cost
/// is bounded by quota mode and review routing.
pub const DEFAULT_MAX_PER_TURN: u16 = 32;
/// The valid calls-per-turn range, for agent-kind defaults and session
/// overrides alike.
pub const MAX_PER_TURN: std::ops::RangeInclusive<u16> = 1..=256;

/// What a stored or submitted `calls` object may carry: the current fields,
/// and the lifetime cap `max_per_session` that per-turn budgets replaced.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallsPolicyWire {
    #[serde(default)]
    review: ReviewPreferences,
    enabled: bool,
    targets: Vec<CallTarget>,
    default: String,
    max_concurrent: u16,
    #[serde(default, deserialize_with = "present")]
    max_per_turn: Option<u16>,
    #[serde(default, deserialize_with = "present")]
    max_per_session: Option<u16>,
    #[serde(default = "enabled_by_default")]
    images: bool,
    #[serde(default)]
    self_images: bool,
    #[serde(default = "enabled_by_default")]
    self_calls: bool,
}

/// A budget field is either omitted or a number: an explicit `null` is
/// refused, so presence can always be told from the decoded value.
fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<u16>, D::Error> {
    u16::deserialize(deserializer).map(Some)
}

impl From<CallsPolicyWire> for CallsPolicy {
    fn from(wire: CallsPolicyWire) -> Self {
        Self {
            review: wire.review,
            enabled: wire.enabled,
            targets: wire.targets,
            default: wire.default,
            max_concurrent: wire.max_concurrent,
            max_per_turn: wire
                .max_per_turn
                .or(wire.max_per_session.map(legacy_turn_limit))
                .unwrap_or(DEFAULT_MAX_PER_TURN),
            images: wire.images,
            self_images: wire.self_images,
            self_calls: wire.self_calls,
        }
    }
}

/// A lifetime cap stored before per-turn budgets becomes the per-turn limit:
/// the new default, unless a person had lowered it below that, which is kept.
pub fn legacy_turn_limit(lifetime: u16) -> u16 {
    lifetime.min(DEFAULT_MAX_PER_TURN)
}

fn enabled_by_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallTarget {
    pub agent: String,
    /// A configuration preset of the agent's signed package; none keeps its
    /// own default model and reasoning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// A custom choice instead of a preset: values for the option ids its
    /// presets set (model, reasoning). Never both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<std::collections::BTreeMap<String, String>>,
}

/// A record names a custom choice in its `preset` field as `custom:k=v;k=v`,
/// so durable call records keep their schema.
pub const CUSTOM_PREFIX: &str = "custom:";

fn valid_option_part(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .chars()
            .all(|c| !c.is_control() && !matches!(c, ';' | '=' | ':'))
}

impl CallTarget {
    /// What an admitted call records for this choice.
    pub fn recorded_preset(&self) -> Option<String> {
        if let Some(options) = self.options.as_ref().filter(|options| !options.is_empty()) {
            let pairs: Vec<String> = options.iter().map(|(k, v)| format!("{k}={v}")).collect();
            return Some(format!("{CUSTOM_PREFIX}{}", pairs.join(";")));
        }
        self.preset.clone()
    }
}

/// The values of a recorded `custom:` choice, or `None` for a preset id.
pub fn custom_values(recorded: &str) -> Option<std::collections::BTreeMap<String, String>> {
    let body = recorded.strip_prefix(CUSTOM_PREFIX)?;
    body.split(';')
        .map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (valid_option_part(key) && valid_option_part(value))
                .then(|| (key.to_owned(), value.to_owned()))
        })
        .collect()
}

/// A session's changes to its agent kind's defaults. Absent means inherited.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionTools {
    pub schema: u16,
    #[serde(default)]
    pub memory: MemoryOverride,
    #[serde(default)]
    pub calls: CallsOverride,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recall: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallsOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<Vec<CallTarget>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// Calls one owner turn of this session may admit. Stored beside the
    /// override document (`effort_store`); raising it is widening.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_per_turn: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_calls: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewPreferences {
    pub claude: Vec<String>,
    pub gpt: Vec<String>,
    /// Effort order within a family for reviews not declared high risk.
    /// High-risk reviews always try Max first. Absent in older stores.
    #[serde(default)]
    pub claude_effort: ReviewEffort,
    #[serde(default)]
    pub gpt_effort: ReviewEffort,
}

/// `max` keeps the historical strongest-first order; `standard` starts at
/// medium/default effort and escalates only through the remaining presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewEffort {
    #[default]
    Max,
    Standard,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpt: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_effort: Option<ReviewEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpt_effort: Option<ReviewEffort>,
}

impl ReviewOverride {
    fn apply(&self, mut defaults: ReviewPreferences) -> ReviewPreferences {
        if let Some(order) = &self.claude {
            defaults.claude = order.clone();
        }
        if let Some(order) = &self.gpt {
            defaults.gpt = order.clone();
        }
        if let Some(effort) = self.claude_effort {
            defaults.claude_effort = effort;
        }
        if let Some(effort) = self.gpt_effort {
            defaults.gpt_effort = effort;
        }
        defaults
    }
}

impl Default for ReviewPreferences {
    fn default() -> Self {
        Self {
            claude: vec!["opus".into(), "fable".into()],
            // Codex runs only GPT-6.3-Astra for new work (chg-vr90x2). Stored
            // lists naming `sol` stay valid; reviewer pools ignore it.
            gpt: vec!["astra".into()],
            claude_effort: ReviewEffort::Max,
            gpt_effort: ReviewEffort::Max,
        }
    }
}

impl ReviewPreferences {
    pub fn valid(&self) -> bool {
        fn order(values: &[String], allowed: &[&str]) -> bool {
            !values.is_empty()
                && values.len() <= allowed.len()
                && values.iter().all(|v| allowed.contains(&v.as_str()))
                && values.iter().collect::<BTreeSet<_>>().len() == values.len()
        }
        order(&self.claude, &["opus", "fable"]) && order(&self.gpt, &["astra", "sol"])
    }
}

#[cfg(test)]
mod review_preferences_tests {
    use super::*;

    #[test]
    fn legacy_defaults_inherit_and_session_override_is_validated() {
        let base = AgentTools::builtin("codex");
        let mut old = serde_json::to_value(&base).unwrap();
        old["calls"].as_object_mut().unwrap().remove("review");
        let restored: AgentTools = serde_json::from_value(old).unwrap();
        assert_eq!(restored.calls.review, ReviewPreferences::default());
        let sparse: SessionTools = serde_json::from_value(json!({
            "schema":1,"calls":{"review":{"gpt":["sol"]}}
        }))
        .unwrap();
        let mut changed_defaults = restored;
        changed_defaults.calls.review.claude = vec!["fable".into()];
        let inherited = changed_defaults.overlay(&sparse).calls.review;
        assert_eq!(inherited.claude, ["fable"]);
        assert_eq!(inherited.gpt, ["sol"]);
        assert_eq!(inherited.gpt_effort, ReviewEffort::Max);
        let effort: SessionTools = serde_json::from_value(json!({
            "schema":1,"calls":{"review":{"gpt_effort":"standard"}}
        }))
        .unwrap();
        let tuned = AgentTools::builtin("codex").overlay(&effort).calls.review;
        assert_eq!(
            (tuned.gpt_effort, tuned.claude_effort, tuned.gpt),
            (
                ReviewEffort::Standard,
                ReviewEffort::Max,
                ReviewPreferences::default().gpt
            )
        );
        assert!(serde_json::from_value::<ReviewOverride>(json!({"gpt_effort":"min"})).is_err());
        let mut session: SessionTools = serde_json::from_value(json!({
            "schema":1,"calls":{"review":{"claude":["fable","opus"],"gpt":["sol"]}}
        }))
        .unwrap();
        assert!(session.validate());
        assert_eq!(
            base.overlay(&session).calls.review.claude,
            ["fable", "opus"]
        );
        for invalid in [
            json!({"claude":[],"gpt":["astra"]}),
            json!({"claude":["opus","opus"],"gpt":["astra"]}),
            json!({"claude":["sonnet"],"gpt":["astra"]}),
            json!({"claude":["opus"],"gpt":["luna"]}),
        ] {
            session.calls.review = Some(serde_json::from_value(invalid).unwrap());
            assert!(!session.validate());
        }
    }
}

#[cfg(test)]
mod turn_limit_tests {
    use super::*;

    fn continued(current: SessionTools, source: &str, provider: &str) -> SessionTools {
        let calls = AgentTools::builtin(source)
            .overlay(&current)
            .for_caller(source)
            .calls;
        continuation_settings(current, &calls, source, provider, true)
    }

    /// A stored or submitted document as a predecessor wrote it.
    fn legacy_document(cap: serde_json::Value) -> serde_json::Value {
        let mut document = serde_json::to_value(AgentTools::builtin("codex")).unwrap();
        let calls = document["calls"].as_object_mut().unwrap();
        calls.remove("max_per_turn");
        calls.insert("max_per_session".into(), cap);
        document
    }

    #[test]
    fn a_stored_lifetime_cap_becomes_the_default_unless_a_person_lowered_it() {
        for (cap, limit) in [
            (64, 32),
            (1000, 32),
            (256, 32),
            (128, 32),
            (33, 32),
            (32, 32),
            (17, 17),
            (16, 16),
            (15, 15),
            (8, 8),
            (1, 1),
        ] {
            let tools: AgentTools = serde_json::from_value(legacy_document(json!(cap))).unwrap();
            assert_eq!(tools.calls.max_per_turn, limit, "cap {cap}");
            assert!(tools.validate(), "cap {cap}");
            assert_eq!(legacy_turn_limit(cap), limit);
        }
    }

    #[test]
    fn the_limit_wins_over_a_cap_and_only_it_is_written() {
        let mut document = legacy_document(json!(8));
        document["calls"]["max_per_turn"] = json!(32);
        let tools: AgentTools = serde_json::from_value(document).unwrap();
        assert_eq!(tools.calls.max_per_turn, 32);
        let written = serde_json::to_value(&tools).unwrap();
        assert_eq!(written["calls"]["max_per_turn"], 32);
        assert!(written["calls"].get("max_per_session").is_none());
        // A document naming neither gets the built-in limit.
        let mut neither = legacy_document(json!(8));
        neither["calls"]
            .as_object_mut()
            .unwrap()
            .remove("max_per_session");
        let tools: AgentTools = serde_json::from_value(neither).unwrap();
        assert_eq!(tools.calls.max_per_turn, DEFAULT_MAX_PER_TURN);
        assert_eq!(AgentTools::builtin("claude-code").calls.max_per_turn, 32);
        // Other unknown fields are still refused.
        let mut unknown = legacy_document(json!(8));
        unknown["calls"]["max_per_lifetime"] = json!(8);
        assert!(serde_json::from_value::<AgentTools>(unknown).is_err());
    }

    #[test]
    fn the_limit_is_valid_from_one_to_two_hundred_fifty_six() {
        let mut tools = AgentTools::builtin("codex");
        for (limit, valid) in [(0, false), (1, true), (16, true), (256, true), (257, false)] {
            tools.calls.max_per_turn = limit;
            assert_eq!(tools.validate(), valid, "{limit}");
        }
    }

    #[test]
    fn a_session_override_sets_its_own_limit_within_the_same_range() {
        let mut defaults = AgentTools::builtin("codex");
        defaults.calls.max_per_turn = 8;
        let session = |limit: serde_json::Value| -> SessionTools {
            serde_json::from_value(json!({"schema":1,"calls":{"max_per_turn":limit}})).unwrap()
        };
        let raised = session(json!(64));
        assert!(raised.validate());
        assert_eq!(defaults.clone().overlay(&raised).calls.max_per_turn, 64);
        let inherited: SessionTools = serde_json::from_value(json!({"schema":1})).unwrap();
        assert_eq!(defaults.clone().overlay(&inherited).calls.max_per_turn, 8);
        for (limit, valid) in [(0, false), (1, true), (256, true), (257, false)] {
            assert_eq!(session(json!(limit)).validate(), valid, "{limit}");
        }
        // The override keeps refusing unknown fields.
        assert!(
            serde_json::from_value::<SessionTools>(
                json!({"schema":1,"calls":{"max_per_session":8}})
            )
            .is_err()
        );
        // A continuation copies an explicit limit with the other preferences.
        assert_eq!(
            continued(raised, "codex", "claude-code").calls.max_per_turn,
            Some(64)
        );
    }

    #[test]
    fn a_continuation_never_raises_the_limit_its_source_runs_with() {
        let hub = crate::core::Hub::new();
        hub.create_session(crate::core::SessionRegistration {
            id: "source".into(),
            provider: "codex".into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/workspace".into(),
            title: "source".into(),
            origin: crate::core::SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        let source = hub.session_info("source").unwrap().meta;
        // Equal defaults: nothing is written down, the link stays live.
        let copied = hub_inherited_settings(&hub, &source, "claude-code");
        assert_eq!(copied.calls.max_per_turn, None);
        // A lower limit the source only inherits from its kind is carried.
        let mut lowered = AgentTools::builtin("codex");
        lowered.calls.max_per_turn = 4;
        effort_store::store_agent(&hub, "codex", Some(json!(lowered)));
        let copied = hub_inherited_settings(&hub, &source, "claude-code");
        assert_eq!(copied.calls.max_per_turn, Some(4));
        // A higher limit is not: the destination's own default applies.
        let mut raised = AgentTools::builtin("codex");
        raised.calls.max_per_turn = 128;
        effort_store::store_agent(&hub, "codex", Some(json!(raised)));
        let copied = hub_inherited_settings(&hub, &source, "claude-code");
        assert_eq!(copied.calls.max_per_turn, None);
        // An explicit session limit travels as a preference.
        effort_store::store_session(
            &hub,
            "source",
            Some(json!({"schema":1,"calls":{"max_per_turn":8}})),
        );
        let copied = hub_inherited_settings(&hub, &source, "claude-code");
        assert_eq!(copied.calls.max_per_turn, Some(8));
    }

    #[test]
    fn a_stale_client_still_saves_through_the_legacy_field() {
        // A Web bundle from before the change submits `max_per_session`.
        let update: AgentUpdate =
            serde_json::from_value(json!({"settings": legacy_document(json!(64))})).unwrap();
        let settings = update.tools().unwrap().unwrap();
        assert!(settings.validate());
        assert_eq!(settings.calls.max_per_turn, 32);
        // Restoring the built-in defaults carries no settings at all.
        let restore: AgentUpdate = serde_json::from_value(json!({"settings": null})).unwrap();
        assert_eq!(restore.tools(), Ok(None));
    }

    #[test]
    fn a_stale_bundle_that_echoes_the_new_limit_must_reload_instead_of_losing_an_edit() {
        // The old selector wrote `max_per_session: 32` into a response that
        // already held `max_per_turn: 4`: which one the person changed is
        // unknowable, so neither is kept.
        let mut mixed = legacy_document(json!(32));
        mixed["calls"]["max_per_turn"] = json!(4);
        let update: AgentUpdate = serde_json::from_value(json!({"settings": mixed})).unwrap();
        assert_eq!(update.tools(), Err(()));
        // A current client sends only the limit; anything malformed is refused.
        let mut current = legacy_document(json!(1));
        current["calls"]
            .as_object_mut()
            .unwrap()
            .remove("max_per_session");
        current["calls"]["max_per_turn"] = json!(4);
        let update: AgentUpdate = serde_json::from_value(json!({"settings": current})).unwrap();
        assert_eq!(update.tools().unwrap().unwrap().calls.max_per_turn, 4);
        assert!(serde_json::from_value::<AgentUpdate>(json!({"settings": {"schema": 1}})).is_err());
    }

    #[test]
    fn a_save_still_refuses_duplicate_keys_and_nul_presets() {
        let mut current = legacy_document(json!(1));
        current["calls"]
            .as_object_mut()
            .unwrap()
            .remove("max_per_session");
        current["calls"]["max_per_turn"] = json!(4);
        let text = json!({"settings": current}).to_string();
        assert!(serde_json::from_str::<AgentUpdate>(&text).is_ok());
        let duplicated = text.replacen("\"enabled\":true", "\"enabled\":true,\"enabled\":false", 1);
        assert_ne!(duplicated, text, "the fixture has an enabled field");
        assert!(serde_json::from_str::<AgentUpdate>(&duplicated).is_err());
        // An explicit null cannot hide that both budget fields were sent.
        let nulled = text.replacen(
            "\"max_per_turn\":4",
            "\"max_per_turn\":null,\"max_per_session\":32",
            1,
        );
        assert_ne!(nulled, text, "the fixture has a max_per_turn field");
        assert!(serde_json::from_str::<AgentUpdate>(&nulled).is_err());
        // A NUL would be dropped by the settings stores and change what the
        // saved limit was bound to.
        let mut tools = AgentTools::builtin("codex");
        tools.calls.targets[0].preset = Some("sol\u{0}-max".into());
        assert!(!tools.validate());
        tools.calls.targets[0].preset = Some("sol-max".into());
        assert!(tools.validate());
    }

    #[test]
    fn a_policy_stored_before_per_turn_budgets_keeps_loading() {
        let hub = crate::core::Hub::new();
        for (cap, limit) in [(64, 32), (128, 32), (8, 8)] {
            let mut document = legacy_document(json!(cap));
            document["calls"]["enabled"] = json!(false);
            hub.with_settings_mut(|settings| {
                settings.insert("agent_tools:codex".into(), document);
            });
            let (tools, customized) = hub_agent_defaults(&hub, "codex");
            assert!(customized, "cap {cap}");
            assert_eq!(tools.calls.max_per_turn, limit, "cap {cap}");
            // Everything else a person set survives the migration.
            assert!(!tools.calls.enabled);
        }
    }
}

fn valid_agent(agent: &str) -> bool {
    !agent.is_empty()
        && agent.len() <= 64
        && agent
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_targets(targets: &[CallTarget]) -> bool {
    let mut agents = BTreeSet::new();
    targets.len() <= MAX_TARGETS
        && targets.iter().all(|target| {
            CALL_TARGETS.contains(&target.agent.as_str())
                && agents.insert(target.agent.clone())
                && target.preset.as_ref().is_none_or(|preset| {
                    !preset.is_empty()
                            && preset.len() <= 128
                            // The settings stores drop NULs, which would change what a save hashed to.
                            && !preset.contains('\0')
                })
                && target.options.as_ref().is_none_or(|options| {
                    target.preset.is_none()
                        && !options.is_empty()
                        && options.len() <= 4
                        && options
                            .iter()
                            .all(|(k, v)| valid_option_part(k) && valid_option_part(v))
                        && target
                            .recorded_preset()
                            .is_some_and(|recorded| recorded.len() <= 128)
                })
        })
}

fn valid_default(default: &str, targets: &[CallTarget]) -> bool {
    default == AUTO || targets.iter().any(|target| target.agent == default)
}

impl AgentTools {
    /// Memory and agent calls are on. Calls cost tokens only when an agent
    /// decides a change needs a second opinion, which its prompt keeps rare.
    /// Every agent may call the other family, which Auto prefers, and its own.
    pub fn builtin(agent: &str) -> Self {
        let targets = callable(agent).into_iter().map(plain_target).collect();
        Self {
            schema: SCHEMA,
            memory: MemoryTools {
                tools: true,
                recall: true,
            },
            calls: CallsPolicy {
                review: ReviewPreferences::default(),
                enabled: true,
                targets,
                default: AUTO.to_owned(),
                max_concurrent: DEFAULT_MAX_CONCURRENT,
                max_per_turn: DEFAULT_MAX_PER_TURN,
                images: true,
                self_images: false,
                self_calls: true,
            },
        }
    }

    pub fn validate(&self) -> bool {
        self.schema == SCHEMA
            && self.calls.review.valid()
            && valid_targets(&self.calls.targets)
            && valid_default(&self.calls.default, &self.calls.targets)
            && (1..=16).contains(&self.calls.max_concurrent)
            && MAX_PER_TURN.contains(&self.calls.max_per_turn)
    }

    /// Make `caller`'s own family explicit in the targets: appended when only
    /// an older document leaves it out, removed when a person switched it off.
    /// No targets at all still means no calls at all.
    pub fn for_caller(mut self, caller: &str) -> Self {
        let targets = &mut self.calls.targets;
        if !self.calls.self_calls {
            targets.retain(|target| !same_family(&target.agent, caller));
        } else if !targets.is_empty()
            && targets.len() < MAX_TARGETS
            && let Some(own) = own_default(caller)
            && !targets.iter().any(|target| target.agent == own)
        {
            targets.push(plain_target(own));
        }
        if !valid_default(&self.calls.default, &self.calls.targets) {
            AUTO.clone_into(&mut self.calls.default);
        }
        self
    }

    /// Apply a session's override. The result is validated by the caller.
    pub fn overlay(mut self, session: &SessionTools) -> Self {
        if let Some(review) = &session.calls.review {
            self.calls.review = review.apply(self.calls.review);
        }
        if let Some(tools) = session.memory.tools {
            self.memory.tools = tools;
        }
        if let Some(recall) = session.memory.recall {
            self.memory.recall = recall;
        }
        if let Some(enabled) = session.calls.enabled {
            self.calls.enabled = enabled;
        }
        if let Some(targets) = &session.calls.targets {
            self.calls.targets.clone_from(targets);
        }
        if let Some(default) = &session.calls.default {
            self.calls.default.clone_from(default);
        }
        if let Some(limit) = session.calls.max_per_turn {
            self.calls.max_per_turn = limit;
        }
        if let Some(images) = session.calls.images {
            self.calls.images = images;
        }
        if let Some(self_images) = session.calls.self_images {
            self.calls.self_images = self_images;
        }
        if let Some(self_calls) = session.calls.self_calls {
            self.calls.self_calls = self_calls;
        }
        if !valid_default(&self.calls.default, &self.calls.targets) {
            AUTO.clone_into(&mut self.calls.default);
        }
        self
    }
}

impl SessionTools {
    pub fn validate(&self) -> bool {
        self.schema == SCHEMA
            && self
                .calls
                .review
                .as_ref()
                .is_none_or(|review| review.apply(ReviewPreferences::default()).valid())
            && self
                .calls
                .targets
                .as_ref()
                .is_none_or(|targets| valid_targets(targets))
            && self
                .calls
                .default
                .as_ref()
                .is_none_or(|default| default == AUTO || CALL_TARGETS.contains(&default.as_str()))
            && self
                .calls
                .max_per_turn
                .is_none_or(|limit| MAX_PER_TURN.contains(&limit))
    }

    fn is_empty(&self) -> bool {
        *self
            == Self {
                schema: SCHEMA,
                ..Self::default()
            }
    }
}

/// Stored defaults for one agent kind, else the built-in ones.
pub fn agent_defaults(state: &AppState, agent: &str) -> (AgentTools, bool) {
    hub_agent_defaults(&state.hub, agent)
}

fn hub_agent_defaults(hub: &crate::core::Hub, agent: &str) -> (AgentTools, bool) {
    read_defaults(agent, effort_store::agent_document(hub, agent))
}
fn read_defaults(agent: &str, document: Option<serde_json::Value>) -> (AgentTools, bool) {
    document
        .and_then(|value| serde_json::from_value::<AgentTools>(value).ok())
        .filter(AgentTools::validate)
        .map_or_else(
            || (AgentTools::builtin(agent), false),
            |stored| (stored.for_caller(agent), true),
        )
}

pub fn session_override(state: &AppState, session: &str) -> SessionTools {
    hub_session_override(&state.hub, session)
}

fn hub_session_override(hub: &crate::core::Hub, session: &str) -> SessionTools {
    effort_store::session_document(hub, session)
        .and_then(|value| serde_json::from_value::<SessionTools>(value).ok())
        .filter(SessionTools::validate)
        .unwrap_or(SessionTools {
            schema: SCHEMA,
            ..SessionTools::default()
        })
}

/// What a session actually runs with: its agent kind's defaults with its own
/// override applied.
pub fn effective(state: &AppState, session: &crate::core::SessionMeta) -> AgentTools {
    hub_effective(&state.hub, session)
}

/// Call preview and submission have the same frozen upper bound. A policy
/// read failure must not turn an unavailable session into a legacy session.
pub async fn admitted_calls(state: &AppState, meta: &crate::core::SessionMeta) -> CallsPolicy {
    admitted_tools(state, meta).await.calls
}
pub(super) async fn admitted_tools(
    state: &AppState,
    meta: &crate::core::SessionMeta,
) -> AgentTools {
    let mut tools = effective(state, meta);
    let calls = &mut tools.calls;
    match Box::pin(super::agents::policy::current(state, &meta.id)).await {
        Ok(None) => return tools,
        Ok(Some(policy)) => {
            tools.memory.tools &= !policy.denials.contains("memory_tools");
            tools.memory.recall &= !policy.denials.contains("memory_recall");
            calls.enabled &= policy.permits_tool("calls.start");
            if let Some(targets) = &policy.targets {
                calls.targets.retain(|target| {
                    targets.contains(&target.agent)
                        && policy
                            .call_eligibility
                            .as_ref()
                            .is_none_or(|g| grants_target(g, &target.agent, &meta.provider))
                });
                if !valid_default(&calls.default, &calls.targets) {
                    calls.default = AUTO.to_owned();
                }
            }
            if let Some(limit) = policy
                .call_concurrency()
                .and_then(|v| u16::try_from(v).ok())
            {
                calls.max_concurrent = calls.max_concurrent.min(limit);
            }
            if let Some(limit) = policy.delegation.and_then(|v| u16::try_from(v).ok()) {
                calls.max_per_turn = calls.max_per_turn.min(limit);
            }
            calls.enabled &= calls.max_concurrent > 0
                && calls.max_per_turn > 0
                && !policy.denials.contains("calls")
                && policy.actions.as_ref().is_none_or(|a| a.contains("calls"));
            calls.images &= !policy.denials.contains("images");
            calls.self_images &= !policy.denials.contains("self_images");
        }
        Err(cause) => {
            tracing::debug!(
                depth = cause.chain().count(),
                "Session policy unavailable for managed calls"
            );
            tools.memory.tools = false;
            tools.memory.recall = false;
            calls.enabled = false;
            calls.images = false;
            calls.self_images = false;
            calls.targets.clear();
        }
    }
    tools
}

/// A delegated session takes the planner's effective switches, not just the
/// preferences that differ from the planner's Provider defaults. The executor
/// may call exactly the agents the planner may, never its own defaults.
pub(super) fn delegated_settings(
    state: &AppState,
    source: &crate::core::SessionMeta,
    provider: &str,
) -> SessionTools {
    delegated_override(
        effective(state, source),
        &source.provider,
        provider,
        agent_defaults(state, provider).0.calls.self_calls,
    )
}

fn delegated_override(
    tools: AgentTools,
    source: &str,
    provider: &str,
    default_self_calls: bool,
) -> SessionTools {
    let default = Some(tools.calls.default)
        .filter(|default| same_relation(default, source, provider))
        .unwrap_or_else(|| AUTO.to_owned());
    // The planner's grant to spend its own account is not one for another's.
    let self_images = tools.calls.self_images && same_family(source, provider);
    let self_calls = carried_self_calls(&tools.calls.targets, provider, default_self_calls);
    SessionTools {
        schema: SCHEMA,
        memory: MemoryOverride {
            tools: Some(tools.memory.tools),
            recall: Some(tools.memory.recall),
        },
        calls: CallsOverride {
            review: Some(ReviewOverride {
                claude: Some(tools.calls.review.claude),
                gpt: Some(tools.calls.review.gpt),
                claude_effort: Some(tools.calls.review.claude_effort),
                gpt_effort: Some(tools.calls.review.gpt_effort),
            }),
            enabled: Some(tools.calls.enabled),
            targets: Some(tools.calls.targets),
            default: Some(default),
            max_per_turn: Some(tools.calls.max_per_turn),
            images: Some(tools.calls.images),
            self_images: Some(self_images),
            self_calls,
        },
    }
}

/// The own-family switch a copy needs so that `provider` runs with exactly
/// `targets`; `None` where its defaults already say so, which keeps the
/// override readable by a predecessor.
fn carried_self_calls(targets: &[CallTarget], provider: &str, default: bool) -> Option<bool> {
    own_default(provider)?;
    let listed = lists_own(targets, provider);
    (listed != default).then_some(listed)
}

/// Whether `targets` name `provider`'s own family.
fn lists_own(targets: &[CallTarget], provider: &str) -> bool {
    targets
        .iter()
        .any(|target| same_family(&target.agent, provider))
}

/// Whether `agent` is itself, or is another vendor, for both callers. A fixed
/// default chosen as a second opinion must not become a call to oneself after
/// a fork, nor the reverse.
fn same_relation(agent: &str, source: &str, provider: &str) -> bool {
    agent == AUTO || same_family(agent, source) == same_family(agent, provider)
}

/// Copy explicit preferences while preserving links to the destination's defaults.
///
/// Which agent is "itself" changes with the family. An explicit target choice
/// is therefore copied as the agents `source` could actually call (`calls`,
/// its effective policy, names its own family), and only the relations are
/// worked out again: nothing it could not call is added, and nothing it could
/// is lost.
fn continuation_settings(
    mut current: SessionTools,
    calls: &CallsPolicy,
    source: &str,
    provider: &str,
    default_self_calls: bool,
) -> SessionTools {
    if same_family(source, provider) {
        return current;
    }
    if current.calls.targets.is_some() || current.calls.self_calls.is_some() {
        current.calls.self_calls = carried_self_calls(&calls.targets, provider, default_self_calls);
        current.calls.targets = Some(calls.targets.clone());
    }
    if current.calls.default.as_ref().is_some_and(|default| {
        !same_relation(default, source, provider) || !valid_default(default, &calls.targets)
    }) {
        current.calls.default = None;
    }
    // The grant to spend the source's own account is not one for another's.
    if current.calls.self_images == Some(true) {
        current.calls.self_images = None;
    }
    current
}

fn hub_effective(hub: &crate::core::Hub, session: &crate::core::SessionMeta) -> AgentTools {
    hub_agent_defaults(hub, &session.provider)
        .0
        .overlay(&hub_session_override(hub, &session.id))
        .for_caller(&session.provider)
}

/// Whether replacing `session`'s override grants anything its current policy
/// refuses: a memory switch, the calls switch, a call target or a larger
/// calls-per-turn limit (an agent must not lift its own runaway guard). Order,
/// review preference and narrowing are not widening.
pub fn override_widens(
    hub: &crate::core::Hub,
    session: &crate::core::SessionMeta,
    update: &SessionTools,
) -> bool {
    let before = hub_effective(hub, session);
    let after = hub_agent_defaults(hub, &session.provider)
        .0
        .overlay(update)
        .for_caller(&session.provider);
    (after.memory.tools && !before.memory.tools)
        || (after.memory.recall && !before.memory.recall)
        || (after.calls.enabled && !before.calls.enabled)
        || image_widens(&before.calls, &after.calls)
        || after.calls.max_per_turn > before.calls.max_per_turn
        || after
            .calls
            .targets
            .iter()
            .any(|target| !before.calls.targets.contains(target))
}

/// Whether a new session under `provider`'s defaults holds a switch `parent`
/// lacks or a larger calls-per-turn limit. Targets are skipped: they
/// legitimately differ between providers.
pub fn fresh_session_widens(
    hub: &crate::core::Hub,
    parent: &crate::core::SessionMeta,
    provider: &str,
) -> bool {
    let before = hub_effective(hub, parent);
    let after = hub_agent_defaults(hub, provider).0.for_caller(provider);
    (after.memory.tools && !before.memory.tools)
        || (after.memory.recall && !before.memory.recall)
        || (after.calls.enabled && !before.calls.enabled)
        || image_widens(&before.calls, &after.calls)
        || after.calls.max_per_turn > before.calls.max_per_turn
}

fn image_widens(before: &CallsPolicy, after: &CallsPolicy) -> bool {
    (after.images && !before.images) || (after.self_images && !before.self_images)
}

/// Copy a source's explicit preferences for a continuation. A denial it only
/// inherits from its own kind's defaults is written down, so a destination with
/// other defaults does not lose it.
pub fn inherited_settings(
    state: &AppState,
    source: &crate::core::SessionMeta,
    provider: &str,
) -> SessionTools {
    hub_inherited_settings(&state.hub, source, provider)
}

fn hub_inherited_settings(
    hub: &crate::core::Hub,
    source: &crate::core::SessionMeta,
    provider: &str,
) -> SessionTools {
    let policy = hub_effective(hub, source).calls;
    let defaults = hub_agent_defaults(hub, provider).0;
    let mut settings = continuation_settings(
        hub_session_override(hub, &source.id),
        &policy,
        &source.provider,
        provider,
        defaults.calls.self_calls,
    );
    if !policy.images {
        settings.calls.images = Some(false);
    }
    if !policy.self_images {
        settings.calls.self_images = Some(false);
    }
    // A lower limit the source only inherits must not rise to the
    // destination kind's default.
    let destination = defaults.overlay(&settings);
    if policy.max_per_turn < destination.calls.max_per_turn {
        settings.calls.max_per_turn = Some(policy.max_per_turn);
    }
    settings
}

/// What one request may do with the caller's own Provider family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnFamily {
    /// Never: an image call without `self_images`.
    Refused,
    /// As any other agent: when it is one of the targets.
    Listed,
    /// Even when it is no target: an image call with `self_images`, or a
    /// context ask, which reads recorded history for the caller.
    Always,
}

pub fn own_family(policy: &CallsPolicy, request: &crate::managed_calls::Request) -> OwnFamily {
    if request.purpose.is_image() {
        if policy.self_images {
            OwnFamily::Always
        } else {
            OwnFamily::Refused
        }
    } else if request.context.sessions.is_empty() {
        OwnFamily::Listed
    } else {
        OwnFamily::Always
    }
}

/// A refusal no approval can answer, checked before any is asked for.
pub fn capability_refusal(policy: &CallsPolicy, image: bool) -> Option<&'static str> {
    (image && !policy.images).then_some("capability_disabled")
}

/// Why `provider` cannot run an image call for `caller`, or `None`. Admission
/// (through `choose`) and both forms of discovery agree through this.
pub fn image_refusal(policy: &CallsPolicy, caller: &str, provider: &str) -> Option<&'static str> {
    if !policy.images {
        return Some("capability_disabled");
    }
    if same_family(provider, caller) && !policy.self_images {
        return Some("same_agent");
    }
    if !policy.enabled {
        return Some("calls_disabled");
    }
    if !same_family(provider, caller) && !policy.targets.iter().any(|t| t.agent == provider) {
        return Some("policy_denied");
    }
    None
}

/// The session-extension switches a worker launch carries. A change applies
/// at the session's next worker start.
pub fn launch_extensions(
    hub: &crate::core::Hub,
    session: &crate::core::SessionMeta,
) -> crate::runtime_wire::SessionExtensions {
    let mut memory = hub_effective(hub, session).memory;
    if let Some((tools, recall)) = hub.memory_ceiling(&session.id, session.active_agent_no) {
        memory.tools &= tools;
        memory.recall &= recall;
    }
    crate::runtime_wire::SessionExtensions {
        schema: crate::runtime_wire::SESSION_EXTENSIONS_SCHEMA,
        memory_tools: memory.tools,
        memory_recall: memory.recall,
        experiment: hub.session_experiment_overrides(&session.id).map(Box::new),
    }
}

/// A policy that admits `requested` once, as a person approved it: calls are
/// on and the requested agent is a target. Limits still apply.
pub fn allow_once(mut policy: CallsPolicy, caller: &str, requested: &str) -> CallsPolicy {
    policy.enabled = true;
    widen(&mut policy.targets, caller, requested);
    policy
}

fn widen(targets: &mut Vec<CallTarget>, caller: &str, requested: &str) {
    let missing: Vec<&str> = if requested == AUTO {
        if targets.is_empty() {
            callable(caller)
        } else {
            Vec::new()
        }
    } else if CALL_TARGETS.contains(&requested)
        && !targets.iter().any(|target| target.agent == requested)
    {
        vec![requested]
    } else {
        Vec::new()
    };
    targets.extend(missing.into_iter().map(plain_target));
}

/// Turn calls on for one session and allow the agents it just asked for.
/// Only the session's override changes; its kind's defaults stay as they are.
pub fn allow_session(state: &AppState, meta: &crate::core::SessionMeta, requested: &[String]) {
    let mut session = session_override(state, &meta.id);
    let current = effective(state, meta).calls;
    let mut targets = current.targets.clone();
    for agent in requested {
        widen(&mut targets, &meta.provider, agent);
    }
    session.calls.enabled = Some(true);
    if targets != current.targets {
        if lists_own(&targets, &meta.provider) && !current.self_calls {
            session.calls.self_calls = Some(true);
        }
        session.calls.targets = Some(targets);
    }
    effort_store::store_session(&state.hub, &meta.id, Some(json!(session)));
}

/// A requested agent resolved against the session's policy, before readiness.
pub enum Choice {
    /// Ordered candidates; Auto tries each until one is ready.
    Candidates {
        targets: Vec<CallTarget>,
        selection: &'static str,
    },
    Refused(&'static str),
    /// Refused with no question to ask: approval cannot grant this.
    Closed(&'static str),
}

/// Resolve `requested` (an agent id or `auto`) under the parent's policy.
/// `own_family` says how this request may use the caller's own family, worked
/// out from the Provider the session runs now.
pub fn choose(
    policy: &CallsPolicy,
    parent_agent: &str,
    requested: &str,
    own_family: OwnFamily,
) -> Choice {
    let own = |agent: &str| same_family(agent, parent_agent);
    if requested != AUTO && own(requested) {
        match own_family {
            // Not a question a person could answer: never offered, never asked.
            OwnFamily::Refused => return Choice::Refused("same_agent"),
            OwnFamily::Always if !policy.enabled => return Choice::Closed("calls_disabled"),
            OwnFamily::Always => {
                let listed = policy.targets.iter().find(|t| t.agent == requested);
                return Choice::Candidates {
                    targets: vec![listed.cloned().unwrap_or_else(|| plain_target(requested))],
                    selection: "explicit",
                };
            }
            OwnFamily::Listed => {}
        }
    }
    if !policy.enabled {
        return Choice::Refused("calls_disabled");
    }
    // The caller's choice is what a replay must match, even when the policy
    // default turns `auto` into one fixed agent.
    let selection = if requested == AUTO { AUTO } else { "explicit" };
    let requested = if requested != AUTO {
        requested
    } else if own_family == OwnFamily::Refused && own(&policy.default) {
        AUTO
    } else {
        policy.default.as_str()
    };
    if requested != AUTO {
        return match policy
            .targets
            .iter()
            .find(|target| target.agent == requested)
        {
            Some(target) => Choice::Candidates {
                targets: vec![target.clone()],
                selection,
            },
            None => Choice::Refused("policy_denied"),
        };
    }
    // Another vendor reviews more independently, so the own family is last;
    // keep the configured order otherwise.
    let mut targets = policy.targets.clone();
    targets.sort_by_key(|target| own(&target.agent));
    match own_family {
        OwnFamily::Refused => targets.retain(|target| !own(&target.agent)),
        // Antigravity is never spent by Auto without explicit Tools opt-in.
        OwnFamily::Always => {
            if let Some(agent) = own_default(parent_agent)
                && !targets.iter().any(|target| target.agent == agent)
            {
                targets.push(plain_target(agent));
            }
        }
        OwnFamily::Listed => {}
    }
    Choice::Candidates {
        targets,
        selection: AUTO,
    }
}

fn plain_target(agent: &str) -> CallTarget {
    CallTarget {
        agent: agent.to_owned(),
        preset: None,
        options: None,
    }
}

fn agents_listing(state: &AppState) -> Vec<String> {
    let mut agents: BTreeSet<String> = CALL_TARGETS
        .iter()
        .map(|agent| (*agent).to_owned())
        .collect();
    for meta in state.hub.session_list() {
        if valid_agent(&meta.provider) {
            agents.insert(meta.provider);
        }
    }
    agents.into_iter().collect()
}

/// Presets of an agent's newest signed package, for choosing a target model.
/// The option ids an agent's presets set, in their first order.
fn preset_option_ids(state: &AppState, agent: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    if let Some((_, _, package)) = state.provider_catalog.latest_package(agent) {
        for preset in &package.manifest.configuration.presets {
            for id in preset.values.keys() {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
    }
    ids
}

/// Custom choices for the option ids presets set. Labels and choices come
/// from the newest live session of that agent, which reports them as its
/// configuration options; values only presets name are added as they are.
fn option_choices(state: &AppState, agent: &str) -> serde_json::Value {
    let ids = preset_option_ids(state, agent);
    let live: Vec<serde_json::Value> = state
        .hub
        .session_list()
        .into_iter()
        .rev()
        .filter(|meta| {
            meta.provider == agent
                && meta
                    .execution_binding
                    .as_ref()
                    .is_none_or(|b| b.managed_child().is_none())
        })
        .find_map(|meta| state.hub.reported_config_options(&meta.id))
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    let mut preset_values: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    if let Some((_, _, package)) = state.provider_catalog.latest_package(agent) {
        for preset in &package.manifest.configuration.presets {
            for (id, value) in &preset.values {
                let text = value.clone();
                let list = preset_values.entry(id.clone()).or_default();
                if !list.contains(&text) {
                    list.push(text);
                }
            }
        }
    }
    json!(ids.iter().map(|id| {
        let option = live.iter().find(|option| option.get("id").and_then(serde_json::Value::as_str) == Some(id));
        let mut choices: Vec<serde_json::Value> = option
            .and_then(|option| option.get("options"))
            .and_then(serde_json::Value::as_array)
            .map(|values| values.iter().filter_map(|choice| {
                let value = choice.get("value")?;
                let value = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
                Some(json!({"value": value, "name": choice.get("name").and_then(serde_json::Value::as_str).unwrap_or(&value)}))
            }).collect())
            .unwrap_or_default();
        for value in preset_values.get(id).into_iter().flatten() {
            if !choices.iter().any(|choice| choice["value"] == json!(value)) {
                choices.push(json!({"value": value, "name": value}));
            }
        }
        json!({
            "id": id,
            "name": option.and_then(|option| option.get("name")).and_then(serde_json::Value::as_str).unwrap_or(id),
            "choices": choices,
        })
    }).collect::<Vec<_>>())
}

pub fn presets(state: &AppState, agent: &str) -> serde_json::Value {
    presets_on(state, agent, None)
}

/// The signed presets of one exact generation (`(version, digest)`), or of the
/// latest package without one. Review selection must rank the generation a
/// child will actually run.
pub fn presets_on(
    state: &AppState,
    agent: &str,
    generation: Option<(&str, &str)>,
) -> serde_json::Value {
    let package = match generation {
        Some((version, digest)) => state.provider_catalog.package(agent, version, digest),
        None => state
            .provider_catalog
            .latest_package(agent)
            .map(|(_, _, package)| package),
    };
    package
        .map(|package| {
            json!(
                package
                    .manifest
                    .configuration
                    .presets
                    .iter()
                    .filter(|preset| {
                        !(agent == "antigravity"
                            && preset
                                .values
                                .get("model")
                                .is_some_and(|m| crate::account_controls::is_orchestrator_model(m)))
                    })
                    .map(|preset| json!({
                        "id": preset.id, "name": preset.name, "detail": preset.detail,
                        "is_default": preset.is_default, "values": preset.values,
                    }))
                    .collect::<Vec<_>>()
            )
        })
        .unwrap_or_else(|| json!([]))
}

/// The embedded review routing table (docs/review-routing.md), shown
/// read-only in Settings.
static REVIEW_ROUTING: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../models/routing.json")).unwrap_or_default()
});

/// Every call target with its presets. The Web marks the session's own.
fn catalog(state: &AppState) -> serde_json::Value {
    json!({
        "review_routing": &*REVIEW_ROUTING,
        "call_targets": CALL_TARGETS.iter().map(|agent| json!({
            "agent": agent,
            "presets": presets(state, agent),
            "options": option_choices(state, agent),
        })).collect::<Vec<_>>(),
    })
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
) -> Response {
    let owner = &authenticated.principal.user_id;
    let profiles = if let Some(db) = &state.store {
        match (db.profile_cards(owner).await, db.agents(owner).await) {
            (Ok(cards), Ok(heads)) => {
                let mut latest = std::collections::BTreeMap::new();
                for card in &cards {
                    if let Ok((revision, policy)) = db.profile_head(owner, &card.id).await {
                        latest.insert(
                            card.id.clone(),
                            json!({"revision":revision,"concurrency":policy.concurrency}),
                        );
                    }
                }
                let mut limits = std::collections::BTreeMap::new();
                for (id, head) in &heads {
                    if cards.iter().any(|c| c.affected_agents.contains(id)) {
                        let Ok(limit) =
                            super::agents::resources::preview(&state, owner, id, head).await
                        else {
                            return StatusCode::CONFLICT.into_response();
                        };
                        limits.insert(id.clone(), limit);
                    }
                }
                Some((cards, heads, latest, limits))
            }
            _ => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    } else {
        None
    };
    let agents: Vec<_> = agents_listing(&state)
        .into_iter()
        .map(|agent| {
            let (settings, customized) = agent_defaults(&state, &agent);
            let backend = cowboy_provider_sdk::backend::legacy_backend(&agent);
            let sources = profiles.as_ref().map(|(cards,heads,latest,limits)|{
                cards.iter().filter_map(|card|{
                    let crate::store::policy_profiles::registry::Resource::Profile(policy)=&card.resource else {return None};
                    let visible=heads.iter().any(|(id,head)|backend==Some(head.definition.backend_id.as_str()) && card.affected_agents.contains(id));
                    if !visible{return None;}
                    let agents:Vec<_>=heads.iter().filter(|(id,_)|card.affected_agents.contains(id))
                        .map(|(id,head)|json!({"id":id,"name":head.name,"revision":head.current_revision,"effective_concurrency":limits.get(id)})).collect();
                    let consumers:Vec<_>=heads.iter().filter(|(id,_)|cards.iter().any(|c|c.id==card.id && c.affected_agents.contains(id))).map(|(_,head)|&head.name).collect();
                    Some(json!({"id":card.id,"head":latest.get(&card.id),"revision":card.revision,"affected_agents":agents,"shared":card.shared,"consumers":consumers,"concurrency":policy.concurrency,"tool_count":policy.tools.as_ref().map(BTreeSet::len)}))
                }).collect::<Vec<_>>()
            });
            json!({"agent": agent, "settings": settings, "customized": customized,"profiles":sources})
        })
        .collect();
    let mut profiles = std::collections::BTreeMap::new();
    for profile in agents
        .iter()
        .filter_map(|row| row["profiles"].as_array())
        .flatten()
    {
        profiles.insert(
            (profile["id"].as_str(), profile["revision"].as_i64()),
            profile,
        );
    }
    Json(json!({"schema": SCHEMA, "agents": agents, "profiles":profiles.into_values().collect::<Vec<_>>(),"catalog": catalog(&state)}))
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentUpdate {
    /// `null` restores the built-in defaults.
    settings: Option<AgentToolsWire>,
}

/// The defaults as submitted: [`AgentTools`] with the wire form of `calls`, so
/// a duplicate key is still refused and the retired field stays visible.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentToolsWire {
    schema: u16,
    memory: MemoryTools,
    calls: CallsPolicyWire,
}

impl AgentUpdate {
    /// The submitted defaults. A Web bundle from before per-turn budgets
    /// sends the retired `max_per_session` and, spreading the response it
    /// loaded, also the `max_per_turn` it did not edit; which of the two a
    /// person changed cannot be told, so such a save is refused and the page
    /// must reload.
    #[allow(clippy::result_unit_err)]
    pub fn tools(self) -> Result<Option<AgentTools>, ()> {
        let Some(settings) = self.settings else {
            return Ok(None);
        };
        if settings.calls.max_per_session.is_some() && settings.calls.max_per_turn.is_some() {
            return Err(());
        }
        Ok(Some(AgentTools {
            schema: settings.schema,
            memory: settings.memory,
            calls: settings.calls.into(),
        }))
    }
}

pub async fn configure_agent(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path(agent): Path<String>,
    Json(update): Json<AgentUpdate>,
) -> Response {
    // Defaults apply to every session of this agent kind.
    if authenticated.principal.role != crate::admin::AdminRole::Owner {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(settings) = update.tools() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !valid_agent(&agent)
        || settings
            .as_ref()
            .is_some_and(|settings| !settings.validate())
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let settings = settings.map(|settings| settings.for_caller(&agent));
    if let Err(cause) = effort_store::save_owner_defaults(
        &state,
        &authenticated.principal.user_id,
        &agent,
        settings.as_ref().map(|settings| json!(settings)),
    )
    .await
    {
        tracing::warn!(%cause,"owner defaults save failed");
        return StatusCode::CONFLICT.into_response();
    }
    let (settings, customized) = agent_defaults(&state, &agent);
    Json(json!({"schema": SCHEMA, "agent": agent, "settings": settings, "customized": customized}))
        .into_response()
}

pub async fn session_view(state: &AppState, meta: &crate::core::SessionMeta) -> serde_json::Value {
    let (defaults, customized) = agent_defaults(state, &meta.provider);
    let session = session_override(state, &meta.id);
    json!({
        "schema": SCHEMA,
        "session_id": meta.id,
        "agent": meta.provider,
        "defaults": defaults,
        "defaults_customized": customized,
        "override": session,
        "effective": admitted_tools(state,meta).await,
        "catalog": catalog(state),
    })
}

pub async fn session(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path(session): Path<String>,
) -> Response {
    if !session_is_visible(&state.hub, &authenticated.principal, &session) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match state.hub.session_info(&session) {
        Some(info) => Json(session_view(&state, &info.meta).await).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn allowed_override(
    update: &SessionTools,
    policy: &crate::store::policy_profiles::EffectivePolicy,
) -> bool {
    let calls = &update.calls;
    [
        (update.memory.tools, "memory_tools"),
        (update.memory.recall, "memory_recall"),
        (calls.enabled, "calls"),
        (calls.images, "images"),
        (calls.self_images, "self_images"),
    ]
    .iter()
    .all(|(value, permission)| *value != Some(true) || !policy.denials.contains(*permission))
        && calls
            .max_per_turn
            .zip(policy.delegation)
            .is_none_or(|(n, max)| u32::from(n) <= max)
        && calls
            .targets
            .as_ref()
            .zip(policy.targets.as_ref())
            .is_none_or(|(targets, allowed)| targets.iter().all(|t| allowed.contains(&t.agent)))
}
pub async fn configure_session(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path(session): Path<String>,
    Json(update): Json<SessionTools>,
) -> Response {
    if !session_is_visible(&state.hub, &authenticated.principal, &session) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(info) = state.hub.session_info(&session) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !authenticated
        .principal
        .can_mutate(info.meta.owner_user_id.as_deref())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !update.validate() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match Box::pin(super::agents::policy::current(&state, &session)).await {
        Err(_) => return StatusCode::CONFLICT.into_response(),
        Ok(Some(policy)) if !allowed_override(&update, &policy) => {
            return StatusCode::FORBIDDEN.into_response();
        }
        _ => {}
    }
    effort_store::store_session(
        &state.hub,
        &session,
        (!update.is_empty()).then(|| json!(update)),
    );
    Json(session_view(&state, &info.meta).await).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delegated_settings_carry_the_planners_targets_to_another_family() {
        let mut planner = AgentTools::builtin("claude-code");
        planner.calls.default = "codex".into();
        planner.calls.max_per_turn = 7;
        planner.calls.images = false;
        planner.calls.self_images = true;
        planner.memory.recall = false;
        let inherited = delegated_override(planner.clone(), "claude-code", "codex", true);
        assert!(inherited.validate());
        assert_eq!(inherited.calls.self_calls, None);
        let mut codex = AgentTools::builtin("codex");
        codex.calls.enabled = false;
        codex.memory.tools = false;
        // The planner's second opinion and its own account are not the
        // executor's.
        planner.calls.default = AUTO.into();
        planner.calls.self_images = false;
        assert_eq!(codex.overlay(&inherited).for_caller("codex"), planner);
        // A planner that may not call Codex does not hand it to a Codex executor.
        planner.calls.targets.retain(|t| t.agent != "codex");
        let inherited = delegated_override(planner, "claude-code", "codex", true);
        assert_eq!(inherited.calls.self_calls, Some(false));
        let effective = AgentTools::builtin("codex")
            .overlay(&inherited)
            .for_caller("codex");
        assert_eq!(names(&effective.calls), ["claude-code"]);
    }

    fn names(calls: &CallsPolicy) -> Vec<&str> {
        calls.targets.iter().map(|t| t.agent.as_str()).collect()
    }

    fn overriding(calls: serde_json::Value) -> SessionTools {
        let session: SessionTools =
            serde_json::from_value(json!({"schema":1,"calls":calls})).unwrap();
        assert!(session.validate());
        session
    }

    /// What `source` runs with, and what its fork onto `provider` does.
    fn forked(source: &str, provider: &str, current: &SessionTools) -> (CallsPolicy, CallsPolicy) {
        let before = AgentTools::builtin(source)
            .overlay(current)
            .for_caller(source)
            .calls;
        let copied = continuation_settings(current.clone(), &before, source, provider, true);
        assert!(copied.validate());
        let after = AgentTools::builtin(provider)
            .overlay(&copied)
            .for_caller(provider)
            .calls;
        (before, after)
    }

    #[test]
    fn a_fork_works_out_its_own_agent_again() {
        let auto = |calls: &CallsPolicy, caller: &str| match choose(
            calls,
            caller,
            AUTO,
            OwnFamily::Listed,
        ) {
            Choice::Candidates { targets, .. } => {
                targets.into_iter().map(|t| t.agent).collect::<Vec<_>>()
            }
            Choice::Refused(code) | Choice::Closed(code) => vec![code.to_owned()],
        };
        // Saved before the own family was a target: Claude could call both.
        let pinned = overriding(json!({"targets":[{"agent":"codex","preset":"astra-6-3-high"}]}));
        let (claude, codex) = forked("claude-code", "codex", &pinned);
        assert_eq!(auto(&claude, "claude-code"), ["codex", "claude-code"]);
        assert_eq!(auto(&codex, "codex"), ["claude-code", "codex"]);
        assert!(codex.enabled);
        // A pin belongs to its agent, whether or not that is itself now.
        assert_eq!(codex.targets, claude.targets);
        // Forking back changes nothing further.
        let mut back = pinned.clone();
        back.calls.targets = Some(codex.targets);
        assert_eq!(
            forked("codex", "claude-code", &back).1.targets,
            claude.targets
        );
        // Claude switched itself off: the Codex fork may not call Claude, and
        // Codex, which it could call, is now its own.
        let off = overriding(json!({"self_calls":false}));
        let (claude, codex) = forked("claude-code", "codex", &off);
        assert_eq!(names(&claude), ["codex"]);
        assert_eq!(names(&codex), ["codex"]);
        // Claude could call only itself: that stays Claude, not "itself".
        let only = overriding(json!({"targets":[{"agent":"claude-code"}]}));
        let (claude, codex) = forked("claude-code", "codex", &only);
        assert_eq!(names(&claude), ["claude-code"]);
        assert_eq!(names(&codex), ["claude-code"]);
        // Nothing stays nothing, and Antigravity is never added by a fork.
        let none = overriding(json!({"targets":[]}));
        assert!(forked("claude-code", "codex", &none).1.targets.is_empty());
        let (_, antigravity) = forked("claude-code", "antigravity", &pinned);
        assert_eq!(names(&antigravity), ["codex", "claude-code"]);
    }

    #[test]
    fn a_fork_drops_choices_whose_meaning_changed_with_its_family() {
        let copied = |calls, source: &str, provider: &str| {
            let current = overriding(calls);
            let before = AgentTools::builtin(source)
                .overlay(&current)
                .for_caller(source)
                .calls;
            continuation_settings(current, &before, source, provider, true).calls
        };
        // Another vendor would become itself, and itself another vendor.
        for default in ["codex", "claude-code"] {
            let calls = json!({"default":default});
            assert_eq!(copied(calls.clone(), "claude-code", "codex").default, None);
            assert_eq!(
                copied(calls, "claude-code", "claude-deepseek")
                    .default
                    .as_deref(),
                Some(default)
            );
        }
        // A vendor that is another one for both stays the default.
        let third = json!({"default":"antigravity","targets":[{"agent":"antigravity"}]});
        assert_eq!(
            copied(third, "claude-code", "codex").default.as_deref(),
            Some("antigravity")
        );
        // The grant names the source's own account; a denial is kept.
        for (value, kept) in [(true, None), (false, Some(false))] {
            let calls = json!({"self_images":value});
            assert_eq!(copied(calls, "codex", "claude-code").self_images, kept);
        }
    }

    #[test]
    fn older_settings_keep_the_own_family_until_a_person_switches_it_off() {
        let mut stored = json!(AgentTools::builtin("codex"));
        // Written only when off, so a predecessor reads every other document.
        assert!(stored["calls"].get("self_calls").is_none());
        stored["calls"]["targets"] = json!([{"agent":"claude-code"}]);
        let older: AgentTools = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(
            names(&older.for_caller("codex").calls),
            ["claude-code", "codex"]
        );
        stored["calls"]["self_calls"] = json!(false);
        let off: AgentTools = serde_json::from_value(stored).unwrap();
        assert_eq!(json!(off)["calls"]["self_calls"], false);
        let off = off.for_caller("codex").calls;
        assert_eq!(names(&off), ["claude-code"]);
        assert!(matches!(
            choose(&off, "codex", "codex", OwnFamily::Listed),
            Choice::Refused("policy_denied")
        ));
        // A context ask reads history for the caller, so it still may.
        assert!(matches!(
            choose(&off, "codex", "codex", OwnFamily::Always),
            Choice::Candidates { .. }
        ));
    }

    #[test]
    fn frozen_grants_from_before_the_own_family_was_a_target_still_admit_it() {
        let grants: BTreeSet<String> = ["configured:claude-code", "standard:codex"]
            .map(str::to_owned)
            .into();
        assert!(grants_target(&grants, "codex", "codex"));
        assert!(grants_target(&grants, "claude-code", "codex"));
        // Only its own family had that implicit grant.
        assert!(!grants_target(&grants, "codex", "claude-code"));
    }

    #[test]
    fn continuation_keeps_memory_and_review_choices_without_widening_call_targets() {
        let current: SessionTools = serde_json::from_value(json!({"schema":1,"memory":{"tools":false,"recall":false},"calls":{"targets":[{"agent":"codex","preset":"astra-max"}],"review":{"claude":["opus"]}}})).unwrap();
        let calls = AgentTools::builtin("claude-code")
            .overlay(&current)
            .for_caller("claude-code")
            .calls;
        let copied = |provider| {
            continuation_settings(current.clone(), &calls, "claude-code", provider, true)
        };
        let same = copied("claude-code");
        assert!(same.validate());
        assert_eq!(same, current);
        let cross = copied("codex");
        assert!(cross.validate());
        let effective = AgentTools::builtin("codex")
            .overlay(&cross)
            .for_caller("codex");
        assert!(!effective.memory.tools && !effective.memory.recall);
        assert!(effective.calls.enabled);
        assert_eq!(effective.calls.targets, calls.targets);
        assert_eq!(effective.calls.review.claude, vec!["opus"]);
    }

    #[test]
    fn continuation_keeps_default_policy_links_live() {
        let current = SessionTools {
            schema: SCHEMA,
            ..SessionTools::default()
        };
        for provider in ["claude-code", "codex"] {
            let calls = AgentTools::builtin("codex").calls;
            let copied = continuation_settings(current.clone(), &calls, "codex", provider, true);
            assert_eq!(copied, current);
            let mut defaults = AgentTools::builtin(provider);
            assert!(!defaults.clone().overlay(&copied).calls.targets.is_empty());
            defaults.calls.enabled = false;
            defaults.memory.recall = false;
            assert_eq!(defaults.clone().overlay(&copied), defaults);
        }
    }

    #[test]
    fn memory_switches_use_only_the_memory_wire_key() {
        let mut stored = serde_json::to_value(AgentTools::builtin("codex")).unwrap();
        assert_eq!(stored["memory"]["tools"], true);
        assert!(stored.get("matrix").is_none());
        stored["memory"] = serde_json::json!({"tools": false, "recall": true});
        let loaded: AgentTools = serde_json::from_value(stored.clone()).unwrap();
        assert!(!loaded.memory.tools && loaded.memory.recall);
        let old = stored.as_object_mut().unwrap().remove("memory").unwrap();
        stored["matrix"] = old;
        assert!(serde_json::from_value::<AgentTools>(stored).is_err());
        assert!(
            serde_json::from_value::<SessionTools>(json!({"schema":1,"matrix":{"recall":false}}))
                .is_err()
        );
        let session: SessionTools =
            serde_json::from_value(json!({"schema": 1, "memory": {"recall": false}})).unwrap();
        assert_eq!(session.memory.recall, Some(false));
        let effective = AgentTools::builtin("claude-code").overlay(&session);
        assert!(effective.memory.tools && !effective.memory.recall);
    }
    #[test]
    fn calls_are_on_by_default_and_try_other_families_first() {
        let codex = AgentTools::builtin("codex");
        assert!(codex.validate());
        assert!(codex.memory.tools && codex.memory.recall);
        assert!(codex.calls.enabled);
        let agents = |tools: &AgentTools| -> Vec<String> {
            tools
                .calls
                .targets
                .iter()
                .map(|target| target.agent.clone())
                .collect()
        };
        assert_eq!(agents(&codex), ["claude-code", "codex"]);
        assert_eq!(
            agents(&AgentTools::builtin("claude-deepseek")),
            ["codex", "claude-code"]
        );
        let mut disabled = codex.calls.clone();
        disabled.enabled = false;
        assert!(matches!(
            choose(&disabled, "codex", AUTO, OwnFamily::Listed),
            Choice::Refused("calls_disabled")
        ));
        let mut enabled = codex.calls.clone();
        let Choice::Candidates { targets, selection } =
            choose(&enabled, "codex", AUTO, OwnFamily::Listed)
        else {
            panic!("auto must offer candidates");
        };
        assert_eq!(selection, AUTO);
        assert_eq!(targets[0].agent, "claude-code");
        assert_eq!(targets[1].agent, "codex");
        // Its own family is a target like any other, pin included.
        enabled.targets[1].preset = Some("astra-6-3-high".into());
        for caller in ["codex", "codex-deepseek"] {
            let Choice::Candidates { targets, selection } =
                choose(&enabled, caller, "codex", OwnFamily::Listed)
            else {
                panic!("{caller} may call codex");
            };
            assert_eq!(selection, "explicit");
            assert_eq!(targets, enabled.targets[1..]);
        }
        // A fixed default still records the caller's `auto` for replays.
        enabled.default = "claude-code".into();
        let Choice::Candidates { targets, selection } =
            choose(&enabled, "codex", AUTO, OwnFamily::Listed)
        else {
            panic!("a fixed default must offer its target");
        };
        assert_eq!(
            (targets.len(), targets[0].agent.as_str(), selection),
            (1, "claude-code", AUTO)
        );
        // It may be the fixed default, until it is switched off.
        let mut stored = AgentTools::builtin("claude-code");
        stored.calls.default = "claude-code".into();
        assert_eq!(stored.clone().for_caller("claude-code"), stored);
        stored.calls.self_calls = false;
        let cleaned = stored.for_caller("claude-code");
        assert_eq!(agents(&cleaned), ["codex"]);
        assert_eq!(cleaned.calls.default, AUTO);
    }

    #[test]
    fn a_custom_choice_records_its_values_in_the_preset_field() {
        let custom = CallTarget {
            agent: "codex".into(),
            preset: None,
            options: Some(
                [("model", "gpt-6-astra"), ("reasoning_effort", "high")]
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .into(),
            ),
        };
        assert!(valid_targets(std::slice::from_ref(&custom)));
        let recorded = custom.recorded_preset().unwrap();
        assert_eq!(recorded, "custom:model=gpt-6-astra;reasoning_effort=high");
        assert_eq!(custom_values(&recorded), custom.options);
        assert_eq!(custom_values("astra-max"), None);
        // Never both, and never a separator inside a value.
        let mut both = custom.clone();
        both.preset = Some("astra-max".into());
        assert!(!valid_targets(&[both]));
        let mut forged = custom;
        forged.options = Some([("model".to_owned(), "a;b=c".to_owned())].into());
        assert!(!valid_targets(&[forged]));
    }

    #[test]
    fn an_approval_admits_the_requested_agent_once() {
        let mut calls = AgentTools::builtin("claude-code").calls;
        calls.enabled = false;
        calls.targets.clear();
        assert!(matches!(
            choose(&calls, "claude-code", "codex", OwnFamily::Listed),
            Choice::Refused("calls_disabled")
        ));
        let once = allow_once(calls.clone(), "claude-code", "codex");
        assert!(matches!(
            choose(&once, "claude-code", "codex", OwnFamily::Listed),
            Choice::Candidates {
                selection: "explicit",
                ..
            }
        ));
        // Approving Auto restores the built-in targets, its own family last.
        let once = allow_once(calls, "claude-code", AUTO);
        let agents: Vec<_> = once
            .targets
            .iter()
            .map(|target| target.agent.as_str())
            .collect();
        assert_eq!(agents, ["codex", "claude-code"]);
    }

    #[test]
    fn sessions_override_only_what_they_name_and_policy_limits_hold() {
        let defaults = AgentTools::builtin("claude-code");
        let session = SessionTools {
            schema: SCHEMA,
            memory: MemoryOverride {
                tools: None,
                recall: Some(false),
            },
            calls: CallsOverride {
                review: None,
                enabled: Some(true),
                targets: Some(vec![CallTarget {
                    agent: "codex".into(),
                    preset: Some("astra-max".into()),
                    options: None,
                }]),
                default: Some("claude-code".into()),
                max_per_turn: None,
                images: None,
                self_images: None,
                self_calls: None,
            },
        };
        assert!(session.validate());
        let effective = defaults.overlay(&session);
        assert!(effective.memory.tools && !effective.memory.recall);
        assert!(effective.calls.enabled);
        // A default naming a removed target falls back to Auto.
        assert_eq!(effective.calls.default, AUTO);
        assert!(effective.validate());
        assert!(matches!(
            choose(
                &effective.calls,
                "codex-deepseek",
                "claude-code",
                OwnFamily::Listed
            ),
            Choice::Refused("policy_denied")
        ));
        let mut invalid = AgentTools::builtin("codex");
        invalid.calls.targets.push(CallTarget {
            agent: "claude-code".into(),
            preset: None,
            options: None,
        });
        assert!(!invalid.validate());
        invalid = AgentTools::builtin("codex");
        invalid.calls.targets[0].agent = "grok".into();
        assert!(!invalid.validate());
        invalid = AgentTools::builtin("codex");
        invalid.calls.max_concurrent = 0;
        assert!(!invalid.validate());
        assert!(
            SessionTools {
                schema: SCHEMA,
                ..SessionTools::default()
            }
            .is_empty()
        );
    }

    fn policy(images: bool, self_images: bool) -> CallsPolicy {
        let mut calls = AgentTools::builtin("codex").calls;
        calls.images = images;
        calls.self_images = self_images;
        calls
    }

    fn agents(choice: Choice) -> Vec<String> {
        match choice {
            Choice::Candidates { targets, .. } => targets.into_iter().map(|t| t.agent).collect(),
            Choice::Refused(code) | Choice::Closed(code) => vec![code.to_owned()],
        }
    }

    fn ask(document: &str) -> crate::managed_calls::Request {
        crate::managed_calls::Request::parse(document.as_bytes()).unwrap()
    }

    #[test]
    fn antigravity_serves_explicit_fresh_read_only_rounds() {
        let context = ask(
            r#"{"schema":1,"request_id":"a","purpose":"analysis","instruction":"what did we decide?","context":{"scope":"current-worktree","sessions":[{"session_id":"sess-1","before":9}]},"access":"read-only","conversation":{"mode":"fresh"}}"#,
        );
        let plain = ask(
            r#"{"schema":1,"request_id":"b","purpose":"analysis","instruction":"Summarize","context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}}"#,
        );
        let schema = crate::managed_calls::review::output_schema();
        let review = ask(&format!(
            r#"{{"schema":1,"request_id":"c","purpose":"review","instruction":"Review","context":{{"scope":"current-worktree"}},"access":"read-only","conversation":{{"mode":"fresh"}},"output":{{"format":"json_schema","schema":{schema}}}}}"#
        ));
        // Any schema but Cowboy's own review schema is refused.
        let custom = ask(
            r#"{"schema":1,"request_id":"f","purpose":"review","instruction":"Review","context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"},"output":{"format":"json_schema","schema":{"type":"object"}}}"#,
        );
        // A prompt agy would read as a slash command never reaches it.
        let slash = ask(
            r#"{"schema":1,"request_id":"h","purpose":"analysis","instruction":"/tmp/notes.md: summarize","context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}}"#,
        );
        let bom = ask(
            r#"{"schema":1,"request_id":"i","purpose":"analysis","instruction":"\ufeff\u0085 /tmp/notes.md","context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}}"#,
        );
        let structured_analysis = ask(&format!(
            r#"{{"schema":1,"request_id":"g","purpose":"analysis","instruction":"Summarize","context":{{"scope":"current-worktree"}},"access":"read-only","conversation":{{"mode":"fresh"}},"output":{{"format":"json_schema","schema":{schema}}}}}"#
        ));
        let design = ask(&format!(
            r#"{{"schema":1,"request_id":"d","purpose":"design_review","instruction":"Review the plan","context":{{"scope":"current-worktree"}},"access":"read-only","conversation":{{"mode":"fresh"}},"output":{{"format":"json_schema","schema":{}}}}}"#,
            crate::managed_calls::review::output_schema()
        ));
        // A review without the checked schema would be an unchecked verdict.
        let text_review = ask(
            r#"{"schema":1,"request_id":"j","purpose":"review","instruction":"Review","context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}}"#,
        );
        let structured_history = ask(
            r#"{"schema":1,"request_id":"e","purpose":"analysis","instruction":"what?","context":{"scope":"current-worktree","sessions":[{"session_id":"sess-1"}]},"access":"read-only","conversation":{"mode":"fresh"},"output":{"format":"json_schema","schema":{"type":"object"}}}"#,
        );
        let on = policy(true, false);
        for request in [&context, &plain, &review, &design] {
            assert_eq!(
                choose_context_only(&on, "codex", "antigravity", request, false)
                    .unwrap()
                    .agent,
                "antigravity"
            );
        }
        // Continued rounds are admitted for analysis and review alike.
        for request in [&plain, &review, &design] {
            assert_eq!(
                choose_context_only(&on, "codex", "antigravity", request, true)
                    .unwrap()
                    .agent,
                "antigravity"
            );
        }
        // Technical boundaries stay enforced: no non-review JSON schema, no
        // text-only reviews, no leading slash commands.
        for (request, continued) in [
            (&structured_history, false),
            (&custom, false),
            (&text_review, false),
            (&slash, false),
            (&bom, false),
            (&structured_analysis, false),
        ] {
            assert_eq!(
                choose_context_only(&on, "codex", "antigravity", request, continued).err(),
                Some("unsupported_capability")
            );
        }
        // Same-vendor Antigravity reviews are admitted here (same-model
        // exclusion is enforced during review routing).
        for request in [&review, &design, &context] {
            assert!(choose_context_only(&on, "antigravity", "antigravity", request, false).is_ok());
        }
        // Opt-in Tools target preset is inherited on explicit calls.
        let mut opted_in = AgentTools::builtin("codex");
        opted_in.calls.targets.push(CallTarget {
            agent: "antigravity".to_owned(),
            preset: Some("gemini-neon-high".to_owned()),
            options: None,
        });
        assert!(opted_in.validate());
        assert_eq!(
            choose_context_only(&opted_in.calls, "codex", "antigravity", &plain, false)
                .unwrap()
                .preset
                .as_deref(),
            Some("gemini-neon-high")
        );
        let mut off = on.clone();
        off.enabled = false;
        assert_eq!(
            choose_context_only(&off, "codex", "antigravity", &context, false).err(),
            Some("calls_disabled")
        );
        // Never a policy target, approval widening or Auto candidate.
        for caller in ["codex", "claude-code", "antigravity"] {
            assert!(callable(caller).iter().all(|agent| !context_only(agent)));
            let builtin = AgentTools::builtin(caller).calls;
            assert!(
                builtin
                    .targets
                    .iter()
                    .all(|target| !context_only(&target.agent))
            );
            // Auto with own_family fallback never adds Antigravity without explicit Tools opt-in.
            assert!(
                agents(choose(&builtin, caller, AUTO, OwnFamily::Always))
                    .into_iter()
                    .all(|agent| !context_only(&agent)),
                "caller {caller} auto leaked antigravity"
            );
        }
    }

    #[test]
    fn stored_policies_without_the_image_fields_keep_todays_behaviour() {
        let mut stored = json!(AgentTools::builtin("codex"));
        stored["calls"].as_object_mut().unwrap().remove("images");
        stored["calls"]
            .as_object_mut()
            .unwrap()
            .remove("self_images");
        let stored: AgentTools = serde_json::from_value(stored).unwrap();
        assert!(stored.calls.images);
        assert!(!stored.calls.self_images);
    }

    #[test]
    fn only_an_image_call_with_self_images_reaches_the_callers_family() {
        let on = policy(true, true);
        assert_eq!(
            agents(choose(&on, "codex", "codex", OwnFamily::Always)),
            ["codex"]
        );
        let refused = OwnFamily::Refused;
        assert_eq!(
            agents(choose(&on, "codex", "codex", refused)),
            ["same_agent"],
            "the switch decides, not the target list"
        );
        assert_eq!(agents(choose(&on, "codex", AUTO, refused)), ["claude-code"]);
        let mut own_default = on.clone();
        own_default.default = "codex".to_owned();
        assert_eq!(
            agents(choose(&own_default, "codex", AUTO, refused)),
            ["claude-code"],
            "a default the image may not use falls back to the others"
        );
        assert_eq!(
            agents(choose(&on, "codex", AUTO, OwnFamily::Always)),
            ["claude-code", "codex"],
            "Auto keeps its order and tries the own family last"
        );
        let mut fixed = on.clone();
        fixed.default = "claude-code".to_owned();
        assert_eq!(
            agents(choose(&fixed, "codex", AUTO, OwnFamily::Always)),
            ["claude-code"],
            "a fixed default stays fixed"
        );
        let mut off = on;
        off.enabled = false;
        assert!(matches!(
            choose(&off, "codex", "codex", OwnFamily::Always),
            Choice::Closed("calls_disabled")
        ));
    }

    #[test]
    fn discovery_refuses_what_admission_refuses() {
        let refusal = |policy: &CallsPolicy, provider| image_refusal(policy, "codex", provider);
        assert_eq!(
            refusal(&policy(false, true), "codex"),
            Some("capability_disabled")
        );
        assert_eq!(refusal(&policy(true, false), "codex"), Some("same_agent"));
        assert_eq!(refusal(&policy(true, true), "codex"), None);
        assert_eq!(refusal(&policy(true, false), "claude-code"), None);
        let mut narrowed = policy(true, true);
        narrowed.targets.clear();
        assert_eq!(refusal(&narrowed, "claude-code"), Some("policy_denied"));
        assert_eq!(refusal(&narrowed, "codex"), None);
    }

    #[test]
    fn a_disabled_capability_is_refused_whatever_approval_would_grant() {
        let off = policy(false, true);
        assert_eq!(capability_refusal(&off, true), Some("capability_disabled"));
        assert_eq!(
            capability_refusal(&allow_once(off.clone(), "codex", "claude-code"), true),
            Some("capability_disabled"),
            "Allow once leaves the switch alone"
        );
        assert_eq!(
            capability_refusal(&off, false),
            None,
            "a review is not an image"
        );
        assert_eq!(capability_refusal(&policy(true, false), true), None);
    }

    #[test]
    fn turning_an_image_switch_on_is_widening() {
        assert!(image_widens(&policy(false, false), &policy(true, false)));
        assert!(image_widens(&policy(true, false), &policy(true, true)));
        assert!(!image_widens(&policy(true, true), &policy(false, false)));
    }

    #[test]
    fn antigravity_sessions_may_opt_antigravity_into_auto_while_defaulting_off() {
        let builtin = AgentTools::builtin("antigravity");
        assert!(
            !builtin
                .calls
                .targets
                .iter()
                .any(|target| target.agent == "antigravity"),
            "Antigravity stays unchecked by default"
        );
        let mut opted = builtin.clone();
        opted.calls.targets.push(CallTarget {
            agent: "antigravity".into(),
            preset: None,
            options: None,
        });
        let preserved = opted.clone().for_caller("antigravity");
        assert!(
            preserved
                .calls
                .targets
                .iter()
                .any(|target| target.agent == "antigravity")
        );
        let Choice::Candidates { targets, selection } =
            choose(&preserved.calls, "antigravity", AUTO, OwnFamily::Always)
        else {
            panic!("expected candidates");
        };
        assert_eq!(selection, AUTO);
        let agents: Vec<&str> = targets.iter().map(|t| t.agent.as_str()).collect();
        assert_eq!(agents.last().copied(), Some("antigravity"));
        assert_eq!(agents.len(), 3);
        // Unchecked Antigravity is still excluded from Auto even when own_family=true.
        let Choice::Candidates { targets, .. } =
            choose(&builtin.calls, "antigravity", AUTO, OwnFamily::Always)
        else {
            panic!("expected candidates");
        };
        assert!(!targets.iter().any(|target| target.agent == "antigravity"));
    }
}
