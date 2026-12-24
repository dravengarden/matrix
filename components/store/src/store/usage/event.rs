//! Which usage events of a Machine are valid.

use std::collections::HashSet;

use anyhow::{Context as _, Result};

fn provider_usage_metrics_within_bounds(
    event: &crate::machine_protocol::ProviderUsageEvent,
) -> bool {
    ![
        event.input_tokens,
        event.output_tokens,
        event.reasoning_tokens,
        event.cache_hit_tokens,
        event.cache_miss_tokens,
    ]
    .into_iter()
    .flatten()
    .any(|value| value > crate::machine_protocol::PROVIDER_USAGE_MAX_TOKENS)
        && event
            .duration_ms
            .is_none_or(|value| value <= crate::machine_protocol::PROVIDER_USAGE_MAX_DURATION_MS)
        && event
            .request_bytes
            .is_none_or(|value| value <= crate::machine_protocol::PROVIDER_USAGE_MAX_REQUEST_BYTES)
        && ![
            event.input_item_count,
            event.tool_count,
            event.system_block_count,
            event.compatibility_fixes,
        ]
        .into_iter()
        .flatten()
        .any(|value| value > crate::machine_protocol::PROVIDER_USAGE_MAX_SHAPE_COUNT)
        && ![
            event.cache_keepalive_interval_ms,
            event.cache_keepalive_source_age_ms,
        ]
        .into_iter()
        .flatten()
        .any(|value| value > crate::machine_protocol::PROVIDER_USAGE_MAX_KEEPALIVE_MS)
        && ![event.search_requests, event.fetch_requests]
            .into_iter()
            .flatten()
            .any(|value| value > crate::machine_protocol::PROVIDER_USAGE_MAX_SERVER_TOOL_REQUESTS)
}

fn valid_provider_usage_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn valid_optional_provider_usage_hex(value: Option<&String>, length: usize) -> bool {
    value.is_none_or(|value| valid_provider_usage_hex(value, length))
}

fn valid_provider_usage_keepalive_algorithm(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_lowercase()
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

fn valid_provider_usage_text(value: &str, max_len: usize) -> bool {
    (1..=max_len).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii() && !byte.is_ascii_control())
}

fn valid_provider_usage_activity_dimensions(values: &[String]) -> bool {
    values.len() <= crate::plugin_host::MAX_ACTIVITY_ENTRIES
        && values
            .iter()
            .all(|value| crate::plugin_host::validate_plugin_id(value).is_ok())
        && values.iter().collect::<HashSet<_>>().len() == values.len()
}

pub(super) fn validate_provider_usage_activity_filter(
    provider: &str,
    from_ms: i64,
    to_ms: i64,
    agents: &[String],
    model_families: &[String],
) -> Result<i64> {
    let window_ms = to_ms.saturating_sub(from_ms);
    if crate::plugin_host::validate_plugin_id(provider).is_err()
        || !(60_000..=i64::from(30 * 86_400) * 1_000).contains(&window_ms)
        || !valid_provider_usage_activity_dimensions(agents)
        || !valid_provider_usage_activity_dimensions(model_families)
    {
        anyhow::bail!("invalid provider usage activity filter");
    }
    Ok(window_ms)
}

fn valid_provider_usage_v3_dimensions(event: &crate::machine_protocol::ProviderUsageEvent) -> bool {
    let session_valid = match event.session_attribution.as_str() {
        "response_lineage" | "prefix_root" | "explicit" => event.session_fingerprint.is_some(),
        "unattributed" => event.session_fingerprint.is_none(),
        _ => false,
    };
    event.protocol == event.upstream_protocol
        && crate::plugin_host::validate_plugin_id(&event.model_family).is_ok()
        && valid_provider_usage_text(&event.request_role, 64)
        && valid_provider_usage_text(&event.client_protocol, 64)
        && valid_provider_usage_text(&event.upstream_protocol, 64)
        && valid_provider_usage_text(&event.translation_mode, 64)
        && valid_provider_usage_text(&event.thinking_mode, 64)
        && valid_provider_usage_text(&event.reasoning_effort, 64)
        && matches!(event.traffic_source.as_str(), "unattributed" | "cowboy")
        && (event.traffic_source != "cowboy" || event.session_attribution == "explicit")
        && session_valid
        && valid_optional_provider_usage_hex(event.session_fingerprint.as_ref(), 32)
        && valid_optional_provider_usage_hex(event.static_prefix_fingerprint.as_ref(), 32)
        && valid_optional_provider_usage_hex(event.request_prefix_fingerprint.as_ref(), 32)
        && valid_optional_provider_usage_hex(event.gateway_build.as_ref(), 16)
        && valid_optional_provider_usage_hex(event.gateway_boot_id.as_ref(), 16)
        && event.static_prefix_fingerprint.is_some()
        && event.request_prefix_fingerprint.is_some()
        && event.gateway_build.is_some()
        && event.gateway_boot_id.is_some()
        && event
            .resolved_model
            .as_ref()
            .is_none_or(|value| valid_provider_usage_text(value, 128))
        && event
            .model_revision
            .as_ref()
            .is_none_or(|value| valid_provider_usage_text(value, 128))
}

fn valid_provider_usage_v4_dimensions(event: &crate::machine_protocol::ProviderUsageEvent) -> bool {
    if !valid_provider_usage_v3_dimensions(event) {
        return false;
    }
    match event.request_purpose.as_str() {
        "interactive" => {
            event.cache_keepalive_outcome == "not_applicable"
                && event.cache_keepalive_algorithm.is_none()
                && event.cache_keepalive_attempt.is_none_or(|value| value == 0)
                && event
                    .cache_keepalive_interval_ms
                    .is_none_or(|value| value == 0)
                && event
                    .cache_keepalive_source_age_ms
                    .is_none_or(|value| value == 0)
                && event.source_request_prefix_fingerprint.is_none()
        }
        "cache_keepalive" => {
            event.session_attribution == "explicit"
                && event.traffic_source == "cowboy"
                && matches!(
                    event.cache_keepalive_outcome.as_str(),
                    "hit" | "miss" | "partial" | "retryable_error" | "terminal_error" | "preempted"
                )
                && event
                    .cache_keepalive_algorithm
                    .as_deref()
                    .is_some_and(valid_provider_usage_keepalive_algorithm)
                && event
                    .cache_keepalive_attempt
                    .is_some_and(|value| (1..=1_000).contains(&value))
                && event
                    .cache_keepalive_interval_ms
                    .is_some_and(|value| value > 0)
                && event.cache_keepalive_source_age_ms.is_some()
                && valid_optional_provider_usage_hex(
                    event.source_request_prefix_fingerprint.as_ref(),
                    32,
                )
                && event.source_request_prefix_fingerprint.is_some()
        }
        _ => false,
    }
}

fn valid_provider_usage_token_algebra(event: &crate::machine_protocol::ProviderUsageEvent) -> bool {
    if event.schema_version < 2 {
        return true;
    }
    match event.usage_observed {
        Some(false) => {
            event.input_tokens.is_none()
                && event.output_tokens.is_none()
                && event.reasoning_tokens.is_none()
                && event.cache_hit_tokens.is_none()
                && event.cache_miss_tokens.is_none()
                && event.cache_observation == "absent"
        }
        Some(true) => {
            let (Some(input), Some(output), Some(reasoning)) = (
                event.input_tokens,
                event.output_tokens,
                event.reasoning_tokens,
            ) else {
                return false;
            };
            if reasoning > output {
                return false;
            }
            match event.cache_observation.as_str() {
                "absent" => event.cache_hit_tokens.is_none() && event.cache_miss_tokens.is_none(),
                "derived" | "explicit" => {
                    let (Some(hit), Some(miss)) = (event.cache_hit_tokens, event.cache_miss_tokens)
                    else {
                        return false;
                    };
                    hit.checked_add(miss) == Some(input)
                }
                _ => false,
            }
        }
        None => false,
    }
}

pub(super) fn validate_provider_usage_event(
    producer_id: &str,
    event: &crate::machine_protocol::ProviderUsageEvent,
) -> Result<()> {
    if event.producer_id != producer_id
        || crate::plugin_host::validate_plugin_id(producer_id).is_err()
        || crate::plugin_host::validate_plugin_id(&event.provider).is_err()
        || crate::plugin_host::validate_plugin_id(&event.agent).is_err()
        || event.account_fingerprint.len() != 16
        || !event
            .account_fingerprint
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
        || !valid_provider_usage_text(&event.model, 128)
        || !(100..=599).contains(&event.status)
        || !matches!(event.schema_version, 1..=4)
        || !valid_provider_usage_text(&event.operation, 64)
        || !valid_provider_usage_text(&event.protocol, 64)
        || !matches!(
            event.cache_observation.as_str(),
            "legacy" | "absent" | "derived" | "explicit"
        )
        || !provider_usage_metrics_within_bounds(event)
        || !valid_provider_usage_token_algebra(event)
    {
        anyhow::bail!("invalid provider usage event");
    }
    if event.schema_version >= 2
        && (event.operation == "legacy"
            || event.protocol == "legacy"
            || event.cache_observation == "legacy"
            || event.usage_observed.is_none()
            || event.completed.is_none()
            || event.streaming.is_none()
            || event.duration_ms.is_none()
            || event.request_bytes.is_none()
            || event.input_item_count.is_none()
            || event.tool_count.is_none()
            || event.system_block_count.is_none()
            || event.has_previous_response_id.is_none()
            || event.compatibility_fixes.is_none())
    {
        anyhow::bail!("incomplete provider usage event");
    }
    if event.schema_version >= 3 && !valid_provider_usage_v3_dimensions(event) {
        anyhow::bail!("invalid version three provider usage dimensions");
    }
    if event.schema_version == 4 && !valid_provider_usage_v4_dimensions(event) {
        anyhow::bail!("invalid version four provider usage dimensions");
    }
    match event.cache_observation.as_str() {
        "absent" if event.cache_hit_tokens.is_some() || event.cache_miss_tokens.is_some() => {
            anyhow::bail!("cache counters require a measured observation");
        }
        "derived" | "explicit"
            if event.usage_observed != Some(true)
                || event.cache_hit_tokens.is_none()
                || event.cache_miss_tokens.is_none() =>
        {
            anyhow::bail!("measured cache observations require complete counters");
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn provider_usage_metric(value: Option<u64>) -> Result<Option<i64>> {
    value
        .map(i64::try_from)
        .transpose()
        .context("provider usage metric overflow")
}

#[cfg(test)]
#[path = "validation_tests.rs"]
pub(in crate::store) mod validation_tests;
