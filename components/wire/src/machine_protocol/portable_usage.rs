//! Usage of named portable accounts (protocol 50) and the closed usage failure
//! classification shared by the Controller and the Machine.
//!
//! A portable account keeps its credential in the account's Service vault,
//! replicated to every Machine at account scope. Its usage runs the Provider's
//! signed collector on one Machine, in the account's own replica scope (the
//! environment a session on that account receives), never with the Machine's
//! Service-account credential. Only a closed reason code leaves the Machine.

use serde::{Deserialize, Serialize};

/// One named portable account's usage query. Answered only by
/// `MachineEvent::PluginHostResponse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableUsageRequest {
    /// Named account whose vault replica the collector runs in.
    pub account_id: crate::provider_account::ProviderAccountId,
    /// Exact active Plugin generation that owns the signed collector.
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
    /// The account vault's current credential generation of `plugin_id`. The
    /// Machine refuses unless its account replica is exactly this generation,
    /// before and after the collector runs.
    pub auth_generation: u64,
    /// The collector's JSON request; the Machine sets its `operation`.
    pub payload: serde_json::Value,
    /// The exact sidecar Plugin generations (the gateways) the
    /// Controller checked for this Machine. All participants share the
    /// collector's vault generation: the Machine refuses unless each account
    /// replica is exactly `auth_generation`, and starts only these sidecars,
    /// so one observation never mixes two credentials or unchecked Plugins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sidecars: Vec<PortableSidecar>,
}

/// One exact sidecar Plugin generation a portable collection may start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableSidecar {
    pub plugin_id: String,
    pub generation_digest: String,
}

/// The signed collector file whose presence declares that it never asks its
/// Provider CLI to redeem a refresh token when the request carries
/// `"token_refresh": false` (it reports authentication required instead).
/// A Provider whose CLI rotates credentials runs named portable usage or
/// resets only with such a collector: a usage poll must never race a
/// session's refresh-token redemption.
pub const REFRESH_FREE_DECLARATION: &str = "collector/portable-account.json";

/// What the refresh-free declaration covers. A `"token_refresh": "request"`
/// claim alone is not evidence: Codex 3.6.16-3.6.18 carried it while the
/// app-server still refreshed an expired token on its own. Usage counts as
/// refresh-free only with a guard the fixed collector names:
/// `"refresh_endpoint_refused"` (Codex 3.6.22: the app-server can reach no
/// refresh endpoint) or `"cli_not_started"` (Grok 3.2.21: the CLI never
/// starts). The banked reset additionally needs `"reset_token_refresh":
/// "request"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // Independent signed declaration claims, not a state.
pub struct RefreshFree {
    pub usage: bool,
    pub reset: bool,
    /// The collector also offers an explicit idle renewal
    /// (`"idle_renewal": "cli_startup"`): asked to `renew`, it starts the
    /// Provider CLI in the account's session home so the CLI's own startup
    /// refresh runs exactly as a session's would; see
    /// [`PortableRenewalRequest`]. Only with refresh-free usage.
    pub renewal: bool,
    /// The collector also offers a document translation turn
    /// (`"translation": "ephemeral_turn"`): asked to `translate`, it runs one
    /// ephemeral, read-only Provider turn that can reach no refresh endpoint;
    /// see [`PortableTranslationRequest`]. Only with refresh-free usage.
    pub translation: bool,
}

/// The translation modes a declaration may name.
pub const TRANSLATION_MODES: [&str; 1] = ["ephemeral_turn"];

/// The idle renewal modes a declaration may name.
pub const IDLE_RENEWAL_MODES: [&str; 1] = ["cli_startup"];

/// The guards a refresh-free declaration may name.
pub const REFRESH_FREE_GUARDS: [&str; 2] = ["refresh_endpoint_refused", "cli_not_started"];

/// The exact signed host declaration for the Antigravity read-only Node probe
/// and portable quota path. Older named-native collectors can refresh on a
/// read and must never be selected for vault accounts.
#[must_use]
pub fn antigravity_portable_host(provider: &str, spec: &cowboy_plugin_sdk::PluginHostSpec) -> bool {
    provider == "antigravity"
        && spec.cli_auth.is_exit()
        && spec.cli_auth_argv == ["--cowboy-auth-probe"]
        && spec.usage.as_ref().is_some_and(|usage| {
            usage.collector.is_named_native()
                && usage.named_native_command.as_deref() == Some("agy-proxy")
                && usage.named_native_args == ["--cowboy-usage"]
        })
}

impl RefreshFree {
    /// Antigravity uses its signed direct collector contract (no host JS
    /// collector). The fixed read-only script never starts agy; explicit
    /// renewal alone starts its existing native usage command.
    #[must_use]
    pub fn for_host(
        provider: &str,
        spec: &cowboy_plugin_sdk::PluginHostSpec,
        text: Option<&str>,
    ) -> Self {
        if antigravity_portable_host(provider, spec) {
            Self {
                usage: true,
                reset: false,
                renewal: true,
                translation: false,
            }
        } else {
            Self::from_declaration(text)
        }
    }
    /// Read a signed host bundle's declaration file, if present.
    #[must_use]
    pub fn from_declaration(text: Option<&str>) -> Self {
        let value = text.and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
        let field = |name: &str| {
            value
                .as_ref()
                .filter(|value| value["schema"] == 1)
                .and_then(|value| value[name].as_str())
                .map(str::to_owned)
        };
        let usage = field("token_refresh").as_deref() == Some("request")
            && field("token_refresh_guard")
                .is_some_and(|guard| REFRESH_FREE_GUARDS.contains(&guard.as_str()));
        Self {
            usage,
            reset: usage && field("reset_token_refresh").as_deref() == Some("request"),
            renewal: usage
                && field("idle_renewal")
                    .is_some_and(|mode| IDLE_RENEWAL_MODES.contains(&mode.as_str())),
            translation: usage
                && field("translation")
                    .is_some_and(|mode| TRANSLATION_MODES.contains(&mode.as_str())),
        }
    }
}

/// Machine protocol of `TranslatePortableBlocks`.
pub const PORTABLE_TRANSLATION_PROTOCOL_VERSION: u16 = 75;
/// At most this many blocks per translation request (as the HTTP route).
pub const MAX_TRANSLATION_BLOCKS: usize = 64;
/// At most this many bytes of source Markdown per request (as the HTTP route).
pub const MAX_TRANSLATION_SOURCE_BYTES: usize = 256 * 1024;
/// At most this many bytes of serialized translation reply leave the Machine.
pub const MAX_TRANSLATION_REPLY_BYTES: usize = 512 * 1024;

/// One source block of a translation request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableTranslationBlock {
    pub id: String,
    pub en_markdown: String,
}

/// One document translation batch on a named portable account (protocol
/// 75). The Machine stages a private copy of the account's sealed credential
/// at exactly `auth_generation`, runs the exact release's collector with
/// `"operation": "translate"` and `"token_refresh": false` (the release must
/// declare refresh-free usage and `"translation": "ephemeral_turn"`), and
/// removes the copy on every exit. Only the bounded reply
/// `{"translations": {id: markdown}, "tokens_used": n}` or a closed reason
/// code leaves the Machine. Answered only by `MachineEvent::PluginHostResponse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableTranslationRequest {
    pub account_id: crate::provider_account::ProviderAccountId,
    /// The exact selected release; the Machine refuses any other.
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
    /// The vault generation the Controller admitted under the account lock.
    pub auth_generation: u64,
    pub model: String,
    pub effort: String,
    pub target_lang: String,
    pub prompt_version: String,
    pub blocks: Vec<PortableTranslationBlock>,
    /// Absolute Unix ms after which the Machine never starts the turn.
    pub expires_at_ms: i64,
}

fn bounded_token(value: &str, max: usize) -> bool {
    (1..=max).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
}

impl PortableTranslationRequest {
    /// Every bound the HTTP route enforces, again: block count, total source
    /// bytes, unique bounded IDs and bounded route fields.
    #[must_use]
    pub fn valid(&self) -> bool {
        let mut ids = std::collections::BTreeSet::new();
        !self.blocks.is_empty()
            && self.blocks.len() <= MAX_TRANSLATION_BLOCKS
            && self
                .blocks
                .iter()
                .map(|block| block.en_markdown.len())
                .sum::<usize>()
                <= MAX_TRANSLATION_SOURCE_BYTES
            && self
                .blocks
                .iter()
                .all(|block| bounded_token(&block.id, 128) && ids.insert(block.id.as_str()))
            && bounded_token(&self.model, 128)
            && bounded_token(&self.effort, 32)
            && bounded_token(&self.target_lang, 32)
            && bounded_token(&self.prompt_version, 32)
    }

    /// The collector input; the Machine adds `operation` and
    /// `token_refresh: false`.
    #[must_use]
    pub fn collector_input(&self) -> serde_json::Value {
        serde_json::json!({
            "model": self.model,
            "effort": self.effort,
            "target_lang": self.target_lang,
            "prompt_version": self.prompt_version,
            "blocks": self.blocks,
            "token_refresh": false,
        })
    }
}

/// Project a collector's translation reply onto the bounded reply: only
/// requested IDs with string Markdown and a nonnegative token count, at most
/// [`MAX_TRANSLATION_REPLY_BYTES`] serialized. `None` when the reply has no
/// translation object or exceeds the bound.
#[must_use]
pub fn project_translation_reply(
    request: &PortableTranslationRequest,
    reply: &serde_json::Value,
) -> Option<serde_json::Value> {
    let translations = reply.get("translations")?.as_object()?;
    let wanted: std::collections::BTreeSet<&str> = request
        .blocks
        .iter()
        .map(|block| block.id.as_str())
        .collect();
    let kept: serde_json::Map<String, serde_json::Value> = translations
        .iter()
        .filter(|(id, value)| wanted.contains(id.as_str()) && value.is_string())
        .map(|(id, value)| (id.clone(), value.clone()))
        .collect();
    let tokens = reply
        .get("tokens_used")
        .and_then(serde_json::Value::as_i64)
        .filter(|tokens| *tokens >= 0)
        .unwrap_or(0);
    let projected = serde_json::json!({"translations": kept, "tokens_used": tokens});
    (serde_json::to_vec(&projected).ok()?.len() <= MAX_TRANSLATION_REPLY_BYTES).then_some(projected)
}

/// Machine protocol of `ConsumePortableReset`.
pub const PORTABLE_RESET_PROTOCOL_VERSION: u16 = 51;

/// One owner-confirmed immediate banked reset of a named portable account:
/// the same signed collector (`consume_reset`), account replica scope and
/// vault generation as its usage, with `"token_refresh": false`. Answered only
/// by `MachineEvent::PluginHostResponse` carrying the closed reset reply
/// (`project_native_reset_reply`); a failure after start keeps `started`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableResetRequest {
    pub account_id: crate::provider_account::ProviderAccountId,
    /// The exact selected release; the Machine refuses any other.
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
    /// The vault generation the Controller admitted under the account lock.
    pub auth_generation: u64,
    /// The bounded collector input (provider, idempotency key, pinned grant).
    pub reset: super::NativeResetRequest,
    /// Absolute Unix ms after which the Machine never starts the reset.
    pub expires_at_ms: i64,
}

/// Machine protocol of `RenewPortableCredential`.
pub const PORTABLE_RENEWAL_PROTOCOL_VERSION: u16 = 52;

/// One idle renewal of a named portable account's sign-in. Usage never
/// redeems a refresh token, so an account no session uses keeps an expired
/// access token and its usage reads report authentication required. The
/// Controller sends this only while no worker of the account runs anywhere:
/// the Machine starts the exact release's collector with `"operation":
/// "renew"` in the account's own session home (never a private copy), under
/// the account's credential guard, and the Provider CLI refreshes there as a
/// session's would. A refreshed credential leaves only through the Machine's
/// ordinary refresh observation and the Service compare-and-swap; the reply
/// carries only a closed outcome (`{"outcome": "renewed" | "unchanged"}`).
/// Answered only by `MachineEvent::PluginHostResponse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableRenewalRequest {
    pub account_id: crate::provider_account::ProviderAccountId,
    /// The exact selected release; the Machine refuses any other, and one
    /// whose signed declaration does not offer idle renewal.
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
    /// The vault generation the Controller admitted under the account lock.
    pub auth_generation: u64,
    /// Absolute Unix ms after which the Machine never starts the renewal.
    pub expires_at_ms: i64,
}

/// Closed outcomes of an idle renewal.
pub const RENEWAL_OUTCOMES: [&str; 2] = ["renewed", "unchanged"];

/// Message of a reset whose result is indeterminate.
pub const RESET_UNKNOWN_MESSAGE: &str =
    "The reset outcome is unknown. Refresh usage before trying again.";

/// Message of a reset refused because the account must sign in again; the
/// shared classifier recognizes it as an authentication failure.
pub const RESET_AUTHENTICATION_MESSAGE: &str =
    "Usage authentication required: sign in again, then refresh usage. No reset was sent.";

/// One bounded display field of a collector reset reply: short printable text
/// without structured payloads (an upstream RPC error body never survives).
fn bounded_text(value: Option<&serde_json::Value>, max: usize) -> Option<String> {
    value
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| {
            !text.is_empty()
                && text.len() <= max
                && text.chars().all(|c| c.is_ascii_graphic() || c == ' ')
                && !text.contains(['{', '}', '[', ']', '"', '\\', '<', '>'])
        })
        .map(str::to_owned)
}

/// A reset grant identifier: bounded and opaque.
fn bounded_credit(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(serde_json::Value::as_str)
        .filter(|id| {
            (1..=128).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
        })
        .map(str::to_owned)
}

/// Project a collector's `consume_reset` reply onto the closed reset reply:
/// `{outcome, credit_id}` or `{error:{message, call_may_have_reached_provider,
/// credit_id}}`, every field bounded. Only explicit evidence decides: a
/// success without a determinate outcome, or a refusal that does not state it
/// never reached the Provider, is unknown.
#[must_use]
pub fn project_reset_reply(reply: &serde_json::Value) -> serde_json::Value {
    let unknown = |credit: Option<String>, message: Option<String>| {
        serde_json::json!({"error": {
            "message": message.unwrap_or_else(|| RESET_UNKNOWN_MESSAGE.to_owned()),
            "call_may_have_reached_provider": true, "credit_id": credit}})
    };
    if let Some(error) = reply.get("error") {
        let credit = bounded_credit(error.get("credit_id"));
        if error.get("call_may_have_reached_provider") != Some(&serde_json::Value::Bool(false)) {
            return unknown(credit, bounded_text(error.get("message"), 200));
        }
        let raw = error.get("message").and_then(serde_json::Value::as_str);
        // Keep the one signal the Service acts on (authentication backoff).
        let message = if raw
            .is_some_and(|raw| classify_usage_failure(raw) == UsageFailureKind::Authentication)
        {
            Some(RESET_AUTHENTICATION_MESSAGE.to_owned())
        } else {
            bounded_text(error.get("message"), 200)
        }
        .unwrap_or_else(|| "The Provider refused this reset; no reset was sent.".to_owned());
        return serde_json::json!({"error": {"message": message,
            "call_may_have_reached_provider": false, "credit_id": credit}});
    }
    let credit = bounded_credit(reply.get("credit_id"));
    match bounded_text(reply.get("outcome"), 120) {
        Some(outcome)
            if !matches!(
                outcome.to_ascii_lowercase().as_str(),
                "unknown" | "indeterminate" | "pending"
            ) =>
        {
            serde_json::json!({"outcome": outcome, "credit_id": credit})
        }
        _ => unknown(credit, None),
    }
}

/// Coarse kind of a usage collection failure, from its diagnostic text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageFailureKind {
    Transient,
    Authentication,
    Configuration,
    Other,
}

/// Closed reason codes of a portable usage query. Collector output, paths and
/// credentials never leave the Machine; only one of these codes does.
#[must_use]
pub fn portable_usage_error_code(detail: &str) -> &'static str {
    const CLOSED: [&str; 19] = [
        "account_busy",
        "portable_translation_unsupported",
        "portable_translation_failed",
        "portable_translation_cancelled",
        "containment_unavailable",
        "broker_capability_missing",
        "account_exit_unconfirmed",
        "machine_usage_update_required",
        "portable_renewal_unsupported",
        "machine_connection_changed",
        "portable_usage_account_required",
        "portable_usage_busy",
        "portable_usage_replica_pending",
        "portable_usage_authentication_required",
        "portable_usage_collector_unavailable",
        "portable_usage_collector_failed",
        "portable_usage_temporarily_unavailable",
        "portable_usage_throttled",
        "portable_usage_refresh_unsupported",
    ];
    if let Some(code) = CLOSED.iter().find(|code| **code == detail) {
        return code;
    }
    let lower = detail.to_ascii_lowercase();
    // Nothing started: the account replica is not (yet) the vault's
    // generation, or the exact Plugin generation moved before invocation.
    if lower.contains("changed before host invocation") || lower.contains("auth replica") {
        return "portable_usage_replica_pending";
    }
    if lower.contains("has no usage capability")
        || lower.contains("has no signed host bundle")
        || lower.contains("plugin is not active on this machine")
    {
        return "portable_usage_collector_unavailable";
    }
    if provider_throttled(detail) {
        return "portable_usage_throttled";
    }
    match classify_usage_failure(detail) {
        UsageFailureKind::Authentication => "portable_usage_authentication_required",
        UsageFailureKind::Configuration => "portable_usage_collector_unavailable",
        UsageFailureKind::Transient => "portable_usage_temporarily_unavailable",
        UsageFailureKind::Other => "portable_usage_collector_failed",
    }
}

/// The Provider itself asked us to slow down: never retry quickly.
pub fn provider_throttled(detail: &str) -> bool {
    // Not "rate limit": collectors read the "rate limits" endpoints, so their
    // ordinary failures name them.
    let detail = detail.to_ascii_lowercase();
    contains_http_status(&detail, 429)
        || ["too many requests", "rate limited", "rate_limit_exceeded"]
            .iter()
            .any(|needle| detail.contains(needle))
}

pub fn contains_http_status(detail: &str, status: u16) -> bool {
    let status = status.to_string();
    [
        format!(" {status} "),
        format!("http {status}"),
        format!("status {status}"),
        format!("status={status}"),
        format!("status: {status}"),
        format!("\"status\":{status}"),
        format!("\"status\": {status}"),
        format!("error ({status} "),
    ]
    .iter()
    .any(|needle| detail.contains(needle))
}

pub fn classify_usage_failure(detail: &str) -> UsageFailureKind {
    let detail = detail.to_ascii_lowercase();
    if [
        "authentication required",
        "authorization required",
        "unauthorized",
        "forbidden",
        "not signed in",
        "login required",
        "sign in required",
        "refresh token was already used",
        "http 401",
        "http 403",
        "status 401",
        "status 403",
        "401 unauthorized",
        "403 forbidden",
    ]
    .iter()
    .any(|needle| detail.contains(needle))
    {
        return UsageFailureKind::Authentication;
    }
    if [
        "not configured",
        "unsupported",
        "does not expose",
        "method not found",
        "invalid request",
        "has no plugin command",
        "collector argv is empty",
        "spawn plugin command",
    ]
    .iter()
    .any(|needle| detail.contains(needle))
    {
        return UsageFailureKind::Configuration;
    }
    if [
        "timed out",
        "timeout",
        "temporarily unavailable",
        // The Plugin host fence refuses an observation that straddled an
        // installation or authentication change, including the credential
        // refresh a collector performs itself; the next attempt observes the
        // settled generation.
        "changed during host observation",
        "changed before host invocation",
        // A Plugin installation or its reconciliation briefly fences host
        // observations; the account itself is unaffected, so keep its usage.
        "requires install attempt reconciliation",
        "requires machine operation reconciliation",
        "installation requires reconciliation",
        "lifecycle is changing",
        "service unavailable",
        "connection refused",
        "connection reset",
        "connection closed",
        "network error",
        "dns error",
        "failed to connect",
        "http 408",
        "http 409",
        "http 429",
        "status 408",
        "status 409",
        "status 429",
        "408 request timeout",
        "409 conflict",
        "429 too many requests",
    ]
    .iter()
    .any(|needle| detail.contains(needle))
        || (500..=599).any(|status| contains_http_status(&detail, status))
    {
        return UsageFailureKind::Transient;
    }
    UsageFailureKind::Other
}

#[cfg(test)]
mod tests {
    #[test]
    fn antigravity_portable_usage_requires_signed_probe_and_never_spends_resets() {
        let mut spec = cowboy_plugin_sdk::PluginHostSpec::from_json(include_bytes!(
            "../../../../plugins/antigravity/host.json"
        ))
        .unwrap();
        assert_eq!(
            RefreshFree::for_host("antigravity", &spec, None),
            RefreshFree {
                usage: true,
                reset: false,
                renewal: true,
                translation: false
            }
        );
        assert_eq!(
            RefreshFree::for_host("grok", &spec, None),
            RefreshFree::default()
        );
        spec.cli_auth_argv.clear();
        assert_eq!(
            RefreshFree::for_host("antigravity", &spec, None),
            RefreshFree::default()
        );
    }

    use super::*;

    #[test]
    fn only_closed_codes_leave_the_machine() {
        for (detail, code) in [
            ("portable_usage_busy", "portable_usage_busy"),
            (
                "machine_usage_update_required",
                "machine_usage_update_required",
            ),
            (
                "active Plugin or authentication generation changed before host invocation",
                "portable_usage_replica_pending",
            ),
            (
                "session Provider auth replica is missing",
                "portable_usage_replica_pending",
            ),
            (
                "Plugin host command exited 1: account/read: 401 Unauthorized",
                "portable_usage_authentication_required",
            ),
            (
                "Plugin host command exited 1: HTTP 429 Too Many Requests",
                "portable_usage_throttled",
            ),
            (
                "Plugin authentication changed during host observation",
                "portable_usage_temporarily_unavailable",
            ),
            (
                "installed Plugin host has no usage capability",
                "portable_usage_collector_unavailable",
            ),
            (
                "Plugin host command exited 1: /home/x/.codex/auth.json sk-secret",
                "portable_usage_collector_failed",
            ),
        ] {
            assert_eq!(portable_usage_error_code(detail), code, "{detail}");
        }
    }

    #[test]
    fn reset_replies_keep_only_bounded_explicit_evidence() {
        use serde_json::json;
        let unknown = |credit: serde_json::Value| {
            json!({"error": {"message": RESET_UNKNOWN_MESSAGE,
                "call_may_have_reached_provider": true, "credit_id": credit}})
        };
        for (reply, projected) in [
            (
                json!({"outcome": "reset", "credit_id": "grant:1"}),
                json!({"outcome": "reset", "credit_id": "grant:1"}),
            ),
            // A literal unknown outcome is not success.
            (
                json!({"outcome": "unknown", "credit_id": "c1"}),
                unknown(json!("c1")),
            ),
            (json!({"credit_id": "c1"}), unknown(json!("c1"))),
            // A refusal must state it never reached the Provider.
            (
                json!({"error": {"message": "refused"}}),
                json!({"error": {"message": "refused",
                    "call_may_have_reached_provider": true, "credit_id": null}}),
            ),
            (
                json!({"error": {"message": "nearest reset credit changed; refresh and confirm again",
                    "call_may_have_reached_provider": false, "credit_id": "c2"}}),
                json!({"error": {"message": "nearest reset credit changed; refresh and confirm again",
                    "call_may_have_reached_provider": false, "credit_id": "c2"}}),
            ),
            // An upstream RPC error body never leaves; the certainty stays.
            (
                json!({"error": {"message": "consume: {\"code\":-32000,\"token\":\"sk\"}",
                    "call_may_have_reached_provider": false, "credit_id": "bad id with spaces"}}),
                json!({"error": {"message": "The Provider refused this reset; no reset was sent.",
                    "call_may_have_reached_provider": false, "credit_id": null}}),
            ),
            (
                json!({"error": {"message": "account/rateLimits/read: {\"status\":401} 401 Unauthorized",
                    "call_may_have_reached_provider": false}}),
                json!({"error": {"message": RESET_AUTHENTICATION_MESSAGE,
                    "call_may_have_reached_provider": false, "credit_id": null}}),
            ),
        ] {
            assert_eq!(project_reset_reply(&reply), projected, "{reply}");
        }
        assert_eq!(
            classify_usage_failure(RESET_AUTHENTICATION_MESSAGE),
            UsageFailureKind::Authentication
        );
    }

    #[test]
    fn requests_are_closed() {
        let value = serde_json::json!({
            "account_id": "11111111-1111-4111-8111-111111111111",
            "plugin_id": "codex", "plugin_version": "1.0.0",
            "generation_digest": "sha256:x", "auth_generation": 7,
            "payload": {"operation": "collect"},
        });
        let request: PortableUsageRequest = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(request.auth_generation, 7);
        let mut extra = value;
        extra["home"] = serde_json::json!("/tmp");
        assert!(serde_json::from_value::<PortableUsageRequest>(extra).is_err());
    }

    /// Copies of the shipped declarations; `plugins/collector-sidecars.test.js`
    /// pins the files to these exact values (the wire crate's release source
    /// does not carry Plugin files).
    const CODEX_DECLARATION: &str = r#"{"schema":1,"token_refresh":"request","token_refresh_guard":"refresh_endpoint_refused","reset_token_refresh":"request","translation":"ephemeral_turn"}"#;
    const GROK_DECLARATION: &str =
        r#"{"schema":1,"token_refresh":"request","token_refresh_guard":"cli_not_started"}"#;
    const GROK_RENEWAL_DECLARATION: &str = r#"{"schema":1,"token_refresh":"request","token_refresh_guard":"cli_not_started","idle_renewal":"cli_startup"}"#;

    #[test]
    fn only_a_guarded_refresh_free_declaration_is_admitted() {
        let free = |text: &str| RefreshFree::from_declaration(Some(text));
        assert_eq!(RefreshFree::from_declaration(None), RefreshFree::default());
        // Codex 3.6.16-3.6.18 (and Grok 3.2.16-3.2.17): an unguarded claim.
        assert_eq!(
            free(r#"{"schema":1,"token_refresh":"request"}"#),
            RefreshFree::default()
        );
        assert_eq!(
            free(CODEX_DECLARATION),
            RefreshFree {
                usage: true,
                reset: true,
                renewal: false,
                translation: true
            }
        );
        assert_eq!(
            free(GROK_DECLARATION),
            RefreshFree {
                usage: true,
                reset: false,
                renewal: false,
                translation: false
            }
        );
        assert_eq!(
            free(r#"{"schema":1,"token_refresh":"request","token_refresh_guard":"trust me"}"#),
            RefreshFree::default()
        );
        // A reset is never refresh-free without refresh-free usage.
        assert_eq!(
            free(
                r#"{"schema":1,"reset_token_refresh":"request","token_refresh_guard":"cli_not_started"}"#
            ),
            RefreshFree::default()
        );
        assert_eq!(free("not json"), RefreshFree::default());
        assert_eq!(
            free(GROK_RENEWAL_DECLARATION),
            RefreshFree {
                usage: true,
                reset: false,
                renewal: true,
                translation: false
            }
        );
        // Renewal is never offered without refresh-free usage, nor in an
        // unknown mode.
        assert_eq!(
            free(r#"{"schema":1,"idle_renewal":"cli_startup"}"#),
            RefreshFree::default()
        );
        assert!(
            !free(r#"{"schema":1,"token_refresh":"request","token_refresh_guard":"cli_not_started","idle_renewal":"always"}"#)
                .renewal
        );
    }

    #[test]
    fn a_portable_renewal_needs_protocol_52() {
        let command: super::super::MachineCommand = serde_json::from_value(serde_json::json!({
            "command": "renew_portable_credential", "request_id": "r",
            "request": {"account_id": "11111111-1111-4111-8111-111111111111",
                "plugin_id": "grok", "plugin_version": "3.2.22",
                "generation_digest": "sha256:x", "auth_generation": 3,
                "expires_at_ms": 1},
        }))
        .unwrap();
        assert_eq!(
            command.minimum_protocol(),
            PORTABLE_RENEWAL_PROTOCOL_VERSION
        );
        const { assert!(PORTABLE_RENEWAL_PROTOCOL_VERSION <= super::super::MACHINE_PROTOCOL_VERSION) };
        let generic: super::super::MachineCommand = serde_json::from_value(serde_json::json!({
            "command": "invoke_plugin_host", "request_id": "r", "plugin_id": "grok",
            "plugin_version": "3.2.36", "generation_digest": "sha256:x", "auth_generation": 3,
            "operation": "renew_credential", "payload": {},
        }))
        .unwrap();
        assert_eq!(
            generic.minimum_protocol(),
            u16::MAX,
            "never through the generic route"
        );
        let mut extra = serde_json::json!({"account_id": "11111111-1111-4111-8111-111111111111",
            "plugin_id": "grok", "plugin_version": "3.2.22", "generation_digest": "sha256:x",
            "auth_generation": 3, "expires_at_ms": 1});
        assert!(serde_json::from_value::<PortableRenewalRequest>(extra.clone()).is_ok());
        extra["home"] = serde_json::json!("/tmp");
        assert!(serde_json::from_value::<PortableRenewalRequest>(extra).is_err());
    }

    #[test]
    fn translation_needs_refresh_free_usage_and_a_known_mode() {
        let free = |text: &str| RefreshFree::from_declaration(Some(text));
        // Never without refresh-free usage.
        assert!(!free(r#"{"schema":1,"translation":"ephemeral_turn"}"#).translation);
        assert!(
            !free(r#"{"schema":1,"token_refresh":"request","translation":"ephemeral_turn"}"#)
                .translation
        );
        // Never in an unknown mode.
        assert!(
            !free(r#"{"schema":1,"token_refresh":"request","token_refresh_guard":"refresh_endpoint_refused","translation":"session"}"#)
                .translation
        );
        // The pre-translation Codex declaration offers none.
        assert!(
            !free(r#"{"schema":1,"token_refresh":"request","token_refresh_guard":"refresh_endpoint_refused","reset_token_refresh":"request"}"#)
                .translation
        );
        assert!(free(CODEX_DECLARATION).translation);
    }

    fn translation_request() -> serde_json::Value {
        serde_json::json!({
            "account_id": "11111111-1111-4111-8111-111111111111",
            "plugin_id": "codex", "plugin_version": "1.0.0",
            "generation_digest": "sha256:x", "auth_generation": 3,
            "model": "gpt-6-luna", "effort": "low", "target_lang": "zh-CN",
            "prompt_version": "v1",
            "blocks": [{"id": "b0", "en_markdown": "The adapter MUST NOT write."}],
            "expires_at_ms": 1,
        })
    }

    #[test]
    fn a_portable_translation_request_round_trips_and_is_closed() {
        let value = translation_request();
        let request: PortableTranslationRequest = serde_json::from_value(value.clone()).unwrap();
        assert!(request.valid());
        assert_eq!(serde_json::to_value(&request).unwrap(), value);
        let mut extra = value.clone();
        extra["home"] = serde_json::json!("/tmp");
        assert!(serde_json::from_value::<PortableTranslationRequest>(extra).is_err());
        let mut block_extra = value;
        block_extra["blocks"][0]["path"] = serde_json::json!("/etc/passwd");
        assert!(serde_json::from_value::<PortableTranslationRequest>(block_extra).is_err());
        // The collector input never carries the account or the release, and
        // always refuses refresh.
        let input = request.collector_input();
        assert_eq!(input["token_refresh"], false);
        assert!(input.get("account_id").is_none() && input.get("auth_generation").is_none());
    }

    #[test]
    fn a_portable_translation_request_keeps_the_route_bounds() {
        let base: PortableTranslationRequest =
            serde_json::from_value(translation_request()).unwrap();
        let mut empty = base.clone();
        empty.blocks.clear();
        let mut many = base.clone();
        many.blocks = (0..=MAX_TRANSLATION_BLOCKS)
            .map(|i| PortableTranslationBlock {
                id: format!("b{i}"),
                en_markdown: "x".into(),
            })
            .collect();
        let mut large = base.clone();
        large.blocks[0].en_markdown = "x".repeat(MAX_TRANSLATION_SOURCE_BYTES + 1);
        let mut duplicate = base.clone();
        duplicate.blocks.push(duplicate.blocks[0].clone());
        let mut odd_id = base.clone();
        odd_id.blocks[0].id = "b0\n<block>".into();
        let mut odd_model = base;
        odd_model.model = "gpt 6".into();
        for refused in [empty, many, large, duplicate, odd_id, odd_model] {
            assert!(!refused.valid());
        }
    }

    #[test]
    fn a_translation_reply_keeps_only_requested_bounded_blocks() {
        let request: PortableTranslationRequest =
            serde_json::from_value(translation_request()).unwrap();
        let reply = serde_json::json!({
            "translations": {"b0": "适配器 MUST NOT 写入。", "b9": "spoofed", "b1": 3},
            "tokens_used": 42, "auth": "/home/x/.codex/auth.json",
        });
        assert_eq!(
            project_translation_reply(&request, &reply),
            Some(serde_json::json!({
                "translations": {"b0": "适配器 MUST NOT 写入。"}, "tokens_used": 42,
            }))
        );
        assert_eq!(
            project_translation_reply(&request, &serde_json::json!({})),
            None
        );
        let huge = serde_json::json!({
            "translations": {"b0": "x".repeat(MAX_TRANSLATION_REPLY_BYTES)},
        });
        assert_eq!(project_translation_reply(&request, &huge), None);
    }

    #[test]
    fn translation_codes_survive_the_closed_classification() {
        // Both the Machine and the Controller pass every refusal through it.
        for code in [
            "portable_translation_unsupported",
            "portable_translation_failed",
            "portable_translation_cancelled",
            "account_busy",
            "portable_usage_replica_pending",
            "portable_usage_authentication_required",
        ] {
            assert_eq!(portable_usage_error_code(code), code);
            assert_eq!(
                portable_usage_error_code(portable_usage_error_code(code)),
                code
            );
        }
    }

    #[test]
    fn a_portable_translation_needs_protocol_75_and_never_the_generic_route() {
        let command: super::super::MachineCommand = serde_json::from_value(serde_json::json!({
            "command": "translate_portable_blocks", "request_id": "r",
            "request": translation_request(),
        }))
        .unwrap();
        assert_eq!(
            command.minimum_protocol(),
            PORTABLE_TRANSLATION_PROTOCOL_VERSION
        );
        assert!(command.minimum_protocol() > PORTABLE_RENEWAL_PROTOCOL_VERSION);
        const {
            assert!(
                PORTABLE_TRANSLATION_PROTOCOL_VERSION <= super::super::MACHINE_PROTOCOL_VERSION
            );
        };
        // Serialized-account latching and revocation drain see it.
        let latched = command.credential_account().unwrap();
        assert_eq!(
            latched,
            super::super::account_admission::SerializedAccount::new(
                "codex",
                &"11111111-1111-4111-8111-111111111111".parse().unwrap(),
            )
        );
        let generic: super::super::MachineCommand = serde_json::from_value(serde_json::json!({
            "command": "invoke_plugin_host", "request_id": "r", "plugin_id": "codex",
            "plugin_version": "1.0.0", "generation_digest": "sha256:x", "auth_generation": 3,
            "operation": "translate_blocks", "payload": {},
        }))
        .unwrap();
        assert_eq!(
            generic.minimum_protocol(),
            u16::MAX,
            "never through the generic route"
        );
    }

    #[test]
    fn a_portable_reset_needs_protocol_51() {
        let command: super::super::MachineCommand = serde_json::from_value(serde_json::json!({
            "command": "consume_portable_reset", "request_id": "r",
            "request": {"account_id": "11111111-1111-4111-8111-111111111111",
                "plugin_id": "codex", "plugin_version": "3.6.20",
                "generation_digest": "sha256:x", "auth_generation": 3,
                "reset": {"provider": "openai", "idempotency_key": "cowboy-reset-1",
                    "expected_credit_id": "credit-1"},
                "expires_at_ms": 1},
        }))
        .unwrap();
        assert_eq!(command.minimum_protocol(), PORTABLE_RESET_PROTOCOL_VERSION);
        const { assert!(PORTABLE_RESET_PROTOCOL_VERSION <= super::super::MACHINE_PROTOCOL_VERSION) };
    }
}
