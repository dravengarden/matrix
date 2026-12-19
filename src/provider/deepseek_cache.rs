//! Cowboy-owned policy for process-local `DeepSeek` prompt-cache protection.

#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

use cowboy_provider_sdk::ConfigurationBehavior;
use sha2::{Digest as _, Sha256};

pub const SESSION_POLICY_ENV: &str = "COWBOY_DEEPSEEK_CACHE_PROTECTION";
/// Gateway upper bound on keepalive replay attempts before auto-stopping.
pub const MAX_ATTEMPTS: u64 = 6;
/// Gateway upper bound on keepalive snapshot age (26 hours) before auto-stopping.
pub const MAX_AGE_MS: u64 = 26 * 3_600_000;

#[must_use]
#[cfg(feature = "full")]
pub fn minimum_hit_tokens() -> u64 {
    crate::plugin_runtime_args::cache_protection_policy().min_hit_tokens
}

#[must_use]
#[cfg(feature = "full")]
pub fn base_interval_ms() -> u32 {
    crate::plugin_runtime_args::cache_protection_policy().interval_ms
}

#[must_use]
#[cfg(feature = "full")]
pub fn unavailable_message() -> String {
    format!(
        "{} is unavailable for this session",
        crate::plugin_runtime_args::cache_protection_policy().option_name
    )
}

#[must_use]
#[cfg(feature = "full")]
pub fn boolean_required_message() -> String {
    format!(
        "{} must be a boolean",
        crate::plugin_runtime_args::cache_protection_policy().option_name
    )
}
pub const CANONICAL_SESSION_HEADER: &str = "X-Matrix-Session-Id";
pub const LEGACY_SESSION_HEADER: &str = "X-Cowboy-Session-Id";
/// Outbound session header for unnegotiated local gateway peers through Wave 4.
#[cfg(feature = "machine-host")]
pub const SESSION_HEADER: &str = LEGACY_SESSION_HEADER;
pub const CANONICAL_CACHE_PROTECTION_HEADER: &str = "X-Matrix-Cache-Protection";
pub const CANONICAL_SESSION_PATH_PREFIX: &str = "/matrix-session/";
#[cfg(feature = "machine-host")]
const GATEWAY_CACHE_PATH: &str = "/internal/cache-protection";
#[cfg(feature = "machine-host")]
const GATEWAY_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);
#[cfg(feature = "machine-host")]
const GATEWAY_STATUS_MAX_BYTES: usize = 4 * 1024;

#[must_use]
pub fn supported_behavior(behavior: &ConfigurationBehavior) -> bool {
    matches!(
        behavior,
        ConfigurationBehavior::AnthropicGatewayV1 | ConfigurationBehavior::OpenaiGatewayV1
    )
}

#[must_use]
#[cfg(feature = "full")]
pub fn selected(
    preferences: &serde_json::Value,
    behavior: &ConfigurationBehavior,
    option_id: &str,
) -> Option<bool> {
    supported_behavior(behavior).then(|| {
        let enabled = preferences
            .get(option_id)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let owner_verified = preferences
            .get(crate::managed_config::CACHE_PROTECTION_OWNER_ID)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        enabled && owner_verified
    })
}

#[must_use]
pub fn opaque_session_id(session_id: &str) -> String {
    format!("{:x}", Sha256::digest(session_id.as_bytes()))
}

pub fn validate_opaque_session_id(value: &str) -> anyhow::Result<&str> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        anyhow::bail!("invalid DeepSeek opaque session id");
    }
    Ok(value)
}

pub fn validate_cache_protection_policy(value: &str) -> anyhow::Result<&str> {
    match value {
        "auto" | "off" => Ok(value),
        _ => anyhow::bail!("invalid DeepSeek cache protection policy"),
    }
}

/// Normalize a canonical/legacy HTTP header pair. Accepts either or both when
/// they carry identical values, and rejects ambiguous conflicting duplicates.
pub fn normalize_header_pair<'a, I>(
    headers: I,
    canonical_name: &str,
    legacy_name: &str,
) -> anyhow::Result<Option<String>>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut resolved: Option<&str> = None;
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case(canonical_name) && !name.eq_ignore_ascii_case(legacy_name) {
            continue;
        }
        let value = value.trim();
        if let Some(previous) = resolved {
            if previous != value {
                anyhow::bail!("ambiguous conflicting headers for {canonical_name} / {legacy_name}");
            }
        } else {
            resolved = Some(value);
        }
    }
    Ok(resolved.map(str::to_owned))
}

/// Accept both `X-Matrix-Session-Id` and its legacy alias, validate once after
/// normalization, and reject conflicting duplicates.
pub fn normalize_session_header<'a, I>(headers: I) -> anyhow::Result<Option<String>>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let Some(value) =
        normalize_header_pair(headers, CANONICAL_SESSION_HEADER, LEGACY_SESSION_HEADER)?
    else {
        return Ok(None);
    };
    validate_opaque_session_id(&value)?;
    Ok(Some(value))
}

/// Accept both `X-Matrix-Cache-Protection` and its legacy alias, validate once
/// after normalization, and reject conflicting duplicates.
pub fn normalize_cache_protection_header<'a, I>(
    headers: I,
    legacy_name: &str,
) -> anyhow::Result<Option<String>>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let Some(value) =
        normalize_header_pair(headers, CANONICAL_CACHE_PROTECTION_HEADER, legacy_name)?
    else {
        return Ok(None);
    };
    validate_cache_protection_policy(&value)?;
    Ok(Some(value))
}

/// Accept and normalize both `/matrix-session/<id>` and its legacy path prefix.
/// Validates the session ID once after normalization and rejects ambiguous
/// stacked/duplicate session path prefixes.
pub fn normalize_session_gateway_path<'a>(
    pathname: &'a str,
    legacy_prefix: &str,
) -> anyhow::Result<(Option<&'a str>, &'a str)> {
    let stripped = pathname
        .strip_prefix(CANONICAL_SESSION_PATH_PREFIX)
        .or_else(|| pathname.strip_prefix(legacy_prefix));
    let Some(after_prefix) = stripped else {
        return Ok((None, pathname));
    };
    let (session_id, rest) = match after_prefix.find('/') {
        Some(idx) => (&after_prefix[..idx], &after_prefix[idx..]),
        None => (after_prefix, ""),
    };
    validate_opaque_session_id(session_id)?;
    if rest.starts_with(CANONICAL_SESSION_PATH_PREFIX) || rest.starts_with(legacy_prefix) {
        anyhow::bail!("ambiguous duplicate session prefix in gateway path");
    }
    Ok((Some(session_id), rest))
}

/// Strip only the four reserved session and cache-protection headers from
/// `existing_claude_headers`, keeping all unrelated custom headers intact, and
/// emit the authoritative session ID and cache-protection policy.
pub fn format_anthropic_custom_headers_override_reserved(
    existing_claude_headers: Option<&str>,
    opaque_session_id: &str,
    cache_policy: Option<&str>,
    legacy_cache_header: &str,
) -> anyhow::Result<String> {
    validate_opaque_session_id(opaque_session_id)?;
    let mut retained = Vec::new();
    for raw_line in existing_claude_headers.unwrap_or_default().lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((name, _)) = line.split_once(':') {
            let name = name.trim();
            if name.eq_ignore_ascii_case(CANONICAL_SESSION_HEADER)
                || name.eq_ignore_ascii_case(LEGACY_SESSION_HEADER)
                || name.eq_ignore_ascii_case(CANONICAL_CACHE_PROTECTION_HEADER)
                || name.eq_ignore_ascii_case(legacy_cache_header)
            {
                continue;
            }
        }
        retained.push(line);
    }
    let effective_policy = match cache_policy {
        Some(policy @ ("auto" | "off")) => Some(policy),
        _ => None,
    };
    let mut headers = retained.join("\n");
    if !headers.is_empty() {
        headers.push('\n');
    }
    headers.push_str(LEGACY_SESSION_HEADER);
    headers.push_str(": ");
    headers.push_str(opaque_session_id);
    if let Some(policy) = effective_policy {
        headers.push('\n');
        headers.push_str(legacy_cache_header);
        headers.push_str(": ");
        headers.push_str(policy);
    }
    Ok(headers)
}

/// Parse, normalize, and rebuild `ANTHROPIC_CUSTOM_HEADERS` for the local
/// Anthropic-compatible gateway, accepting both canonical and legacy aliases
/// while continuing to emit legacy headers for unnegotiated gateway peers.
pub fn format_anthropic_custom_headers(
    existing_claude_headers: Option<&str>,
    opaque_session_id: &str,
    cache_policy: Option<&str>,
    legacy_cache_header: &str,
) -> anyhow::Result<String> {
    validate_opaque_session_id(opaque_session_id)?;
    let mut retained = Vec::new();
    let mut pairs = Vec::new();
    for raw_line in existing_claude_headers.unwrap_or_default().lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            if name.eq_ignore_ascii_case(CANONICAL_SESSION_HEADER)
                || name.eq_ignore_ascii_case(LEGACY_SESSION_HEADER)
                || name.eq_ignore_ascii_case(CANONICAL_CACHE_PROTECTION_HEADER)
                || name.eq_ignore_ascii_case(legacy_cache_header)
            {
                pairs.push((name, value.trim()));
                continue;
            }
        }
        retained.push(line);
    }
    if let Some(existing_id) = normalize_session_header(pairs.iter().copied())?
        && existing_id != opaque_session_id
    {
        anyhow::bail!("conflicting session id header in ANTHROPIC_CUSTOM_HEADERS");
    }
    let existing_policy =
        normalize_cache_protection_header(pairs.iter().copied(), legacy_cache_header)?;
    let effective_policy = match cache_policy {
        Some(policy @ ("auto" | "off")) => {
            if let Some(existing) = existing_policy.as_deref()
                && existing != policy
            {
                anyhow::bail!("conflicting cache protection header in ANTHROPIC_CUSTOM_HEADERS");
            }
            Some(policy)
        }
        _ => existing_policy.as_deref(),
    };
    let mut headers = retained.join("\n");
    if !headers.is_empty() {
        headers.push('\n');
    }
    headers.push_str(LEGACY_SESSION_HEADER);
    headers.push_str(": ");
    headers.push_str(opaque_session_id);
    if let Some(policy) = effective_policy {
        headers.push('\n');
        headers.push_str(legacy_cache_header);
        headers.push_str(": ");
        headers.push_str(policy);
    }
    Ok(headers)
}

#[must_use]
#[cfg(feature = "machine-host")]
pub fn gateway_origin(behavior: &ConfigurationBehavior) -> Option<&'static str> {
    crate::plugin_runtime_args::launch_plugin_ids()
        .into_iter()
        .find(|plugin_id| {
            crate::provider_behavior::legacy_behavior(plugin_id).configuration == *behavior
                && crate::plugin_runtime_args::loopback_origin_for(plugin_id).is_some()
        })
        .and_then(crate::plugin_runtime_args::loopback_origin_for)
}

/// Best-effort removal of a process-local replay snapshot. This request is
/// deliberately independent from the worker lifecycle: callers can spawn it
/// without delaying or interrupting a real agent turn.
#[cfg(feature = "machine-host")]
pub async fn revoke_local_snapshot(
    behavior: &ConfigurationBehavior,
    session_id: &str,
) -> anyhow::Result<()> {
    let origin = gateway_origin(behavior)
        .ok_or_else(|| anyhow::anyhow!("cache protection is unavailable for {behavior:?}"))?;
    let client = reqwest::Client::builder()
        .timeout(GATEWAY_REQUEST_TIMEOUT)
        .build()?;
    client
        .delete(format!("{origin}{GATEWAY_CACHE_PATH}"))
        .header(SESSION_HEADER, opaque_session_id(session_id))
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

/// Read one content-free cache-protection status from the provider gateway on
/// the Machine that owns the session. The response is bounded and validated
/// before it crosses the Machine/controller adapter boundary.
#[cfg(feature = "machine-host")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CacheAdapterRequest {
    configuration: ConfigurationBehavior,
    session_id: String,
}

#[cfg(feature = "machine-host")]
pub async fn handle_adapter_request(
    adapter: &str,
    payload: serde_json::Value,
) -> anyhow::Result<serde_json::Value> {
    let request: CacheAdapterRequest = serde_json::from_value(payload)?;
    if !supported_behavior(&request.configuration)
        || request.session_id.is_empty()
        || request.session_id.len() > 256
        || !request
            .session_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        anyhow::bail!("invalid Provider cache request");
    }
    if adapter == "provider-cache-revoke" {
        revoke_local_snapshot(&request.configuration, &request.session_id).await?;
        return Ok(serde_json::json!({ "revoked": true }));
    }
    local_snapshot_status(&request.configuration, &request.session_id).await
}

#[cfg(feature = "machine-host")]
pub async fn local_snapshot_status(
    behavior: &ConfigurationBehavior,
    session_id: &str,
) -> anyhow::Result<serde_json::Value> {
    let origin = gateway_origin(behavior)
        .ok_or_else(|| anyhow::anyhow!("cache protection is unavailable for {behavior:?}"))?;
    let client = reqwest::Client::builder()
        .timeout(GATEWAY_REQUEST_TIMEOUT)
        .build()?;
    let response = client
        .get(format!("{origin}{GATEWAY_CACHE_PATH}"))
        .header(SESSION_HEADER, opaque_session_id(session_id))
        .send()
        .await?
        .error_for_status()?;
    let body = response.bytes().await?;
    if body.len() > GATEWAY_STATUS_MAX_BYTES {
        anyhow::bail!("cache-protection status exceeded the bounded response size");
    }
    let value: serde_json::Value = serde_json::from_slice(&body)?;
    let state = value.get("state").and_then(serde_json::Value::as_str);
    let algorithm = value.get("algorithm").and_then(serde_json::Value::as_str);
    if !matches!(state, Some("inactive" | "protected")) || algorithm != Some("adaptive-replay-v1") {
        anyhow::bail!("gateway returned an invalid cache-protection status");
    }
    Ok(value)
}

#[must_use]
#[cfg(feature = "full")]
pub fn config_option(
    behavior: &ConfigurationBehavior,
    enabled: bool,
    option_id: &str,
) -> Option<serde_json::Value> {
    supported_behavior(behavior).then(|| {
        let protection = crate::plugin_runtime_args::cache_protection_policy();
        serde_json::json!({
            "id": option_id,
            "name": protection.option_name,
            "description": protection.option_description,
            "category": "model_config",
            "type": "select",
            "currentValue": enabled,
            "options": [
                { "value": true, "name": protection.option_on },
                { "value": false, "name": protection.option_off }
            ]
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: ConfigurationBehavior = ConfigurationBehavior::AnthropicGatewayV1;
    const CODEX: ConfigurationBehavior = ConfigurationBehavior::OpenaiGatewayV1;
    const PORTABLE: ConfigurationBehavior = ConfigurationBehavior::PortableV1;

    #[cfg(feature = "full")]
    #[test]
    fn deepseek_defaults_to_off_and_preserves_explicit_preferences() {
        assert_eq!(
            selected(&serde_json::json!({}), &CODEX, "cache"),
            Some(false)
        );
        // Legacy unverified `true` (old manifest default or SQL backfill) defaults safely to Off.
        assert_eq!(
            selected(
                &serde_json::json!({"deepseek_cache_protection": true}),
                &CLAUDE,
                "deepseek_cache_protection"
            ),
            Some(false)
        );
        // Verified explicit owner opt-in enables paid keepalive.
        assert_eq!(
            selected(
                &serde_json::json!({
                    "deepseek_cache_protection": true,
                    "deepseek_cache_protection_owner": true,
                }),
                &CLAUDE,
                "deepseek_cache_protection"
            ),
            Some(true)
        );
        assert_eq!(
            selected(
                &serde_json::json!({
                    "deepseek_cache_protection": false,
                    "deepseek_cache_protection_owner": true,
                }),
                &CLAUDE,
                "deepseek_cache_protection"
            ),
            Some(false)
        );
        assert_eq!(selected(&serde_json::json!({}), &PORTABLE, "cache"), None);
        let option =
            config_option(&CODEX, false, "cache").expect("DeepSeek cache-protection option");
        assert_eq!(minimum_hit_tokens(), 64_000);
        assert_eq!(option["name"], "Cache protection");
        assert_eq!(option["currentValue"], false);
        assert_eq!(option["options"][0]["name"], "Auto (paid keepalive)");
        assert_eq!(option["options"][1]["name"], "Off · default");
        assert!(
            option["description"]
                .as_str()
                .is_some_and(|description| description.contains("64K"))
        );
        assert_eq!(
            unavailable_message(),
            "Cache protection is unavailable for this session"
        );
        assert_eq!(
            boolean_required_message(),
            "Cache protection must be a boolean"
        );
    }

    #[cfg(feature = "machine-host")]
    #[test]
    fn cache_endpoint_and_opaque_identity_are_provider_scoped_and_content_free() {
        assert_eq!(
            gateway_origin(&CODEX),
            crate::plugin_runtime_args::loopback_origin_for("codex-deepseek")
        );
        assert_eq!(
            gateway_origin(&CLAUDE),
            crate::plugin_runtime_args::loopback_origin_for("claude-deepseek")
        );
        assert_eq!(gateway_origin(&PORTABLE), None);

        let opaque = opaque_session_id("sess-private-value");
        assert_eq!(opaque.len(), 64);
        assert!(opaque.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(!opaque.contains("sess-private-value"));
    }

    #[test]
    fn header_and_path_aliases_normalize_validate_and_reject_conflicts() {
        let id_a = opaque_session_id("sess-a");
        let id_b = opaque_session_id("sess-b");

        // Canonical alone, legacy alone, and identical pair all normalize once.
        assert_eq!(
            normalize_session_header([(CANONICAL_SESSION_HEADER, id_a.as_str())]).unwrap(),
            Some(id_a.clone())
        );
        assert_eq!(
            normalize_session_header([(LEGACY_SESSION_HEADER, id_a.as_str())]).unwrap(),
            Some(id_a.clone())
        );
        assert_eq!(
            normalize_session_header([
                (CANONICAL_SESSION_HEADER, id_a.as_str()),
                (LEGACY_SESSION_HEADER, id_a.as_str()),
            ])
            .unwrap(),
            Some(id_a.clone())
        );
        // Case-insensitive matching works.
        assert_eq!(
            normalize_session_header([("x-matrix-session-id", id_a.as_str())]).unwrap(),
            Some(id_a.clone())
        );
        // Conflicting duplicates fail closed.
        assert!(
            normalize_session_header([
                (CANONICAL_SESSION_HEADER, id_a.as_str()),
                (LEGACY_SESSION_HEADER, id_b.as_str()),
            ])
            .is_err()
        );
        // Invalid value fails even when alias is valid.
        assert!(
            normalize_session_header([
                (CANONICAL_SESSION_HEADER, "not-hex"),
                (LEGACY_SESSION_HEADER, id_a.as_str()),
            ])
            .is_err()
        );
        assert!(normalize_session_header([(CANONICAL_SESSION_HEADER, "not-hex")]).is_err());

        // Cache protection header normalization and conflict rejection.
        let legacy_cache = "X-Legacy-Cache-Protection";
        assert_eq!(
            normalize_cache_protection_header(
                [(CANONICAL_CACHE_PROTECTION_HEADER, "auto")],
                legacy_cache,
            )
            .unwrap(),
            Some("auto".to_owned())
        );
        assert_eq!(
            normalize_cache_protection_header([(legacy_cache, "off")], legacy_cache).unwrap(),
            Some("off".to_owned())
        );
        assert_eq!(
            normalize_cache_protection_header(
                [
                    (CANONICAL_CACHE_PROTECTION_HEADER, "auto"),
                    (legacy_cache, "auto"),
                ],
                legacy_cache,
            )
            .unwrap(),
            Some("auto".to_owned())
        );
        assert!(
            normalize_cache_protection_header(
                [
                    (CANONICAL_CACHE_PROTECTION_HEADER, "auto"),
                    (legacy_cache, "off"),
                ],
                legacy_cache,
            )
            .is_err()
        );
        assert!(
            normalize_cache_protection_header(
                [(CANONICAL_CACHE_PROTECTION_HEADER, "invalid")],
                legacy_cache,
            )
            .is_err()
        );

        // Session gateway path normalization and duplicate prefix rejection.
        let legacy_path_prefix = "/legacy-session/";
        let canonical_path = format!("{CANONICAL_SESSION_PATH_PREFIX}{id_a}/v1/messages");
        assert_eq!(
            normalize_session_gateway_path(&canonical_path, legacy_path_prefix).unwrap(),
            (Some(id_a.as_str()), "/v1/messages")
        );
        let legacy_path = format!("{legacy_path_prefix}{id_a}/v1");
        assert_eq!(
            normalize_session_gateway_path(&legacy_path, legacy_path_prefix).unwrap(),
            (Some(id_a.as_str()), "/v1")
        );
        assert_eq!(
            normalize_session_gateway_path("/v1/messages", legacy_path_prefix).unwrap(),
            (None, "/v1/messages")
        );
        let stacked = format!("{CANONICAL_SESSION_PATH_PREFIX}{id_a}{legacy_path_prefix}{id_b}/v1");
        assert!(normalize_session_gateway_path(&stacked, legacy_path_prefix).is_err());
        let bad_id = format!("{CANONICAL_SESSION_PATH_PREFIX}short/v1");
        assert!(normalize_session_gateway_path(&bad_id, legacy_path_prefix).is_err());
    }
}
