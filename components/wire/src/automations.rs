//! Shared Cowboy Automations contracts: declarative `automation.jsonc`
//! (`cowboy.automation/v1`), closed Profile × Workspace matrix, IANA cron/DST
//! scheduling math, root-anchored directory capture, and pre-decode bounded
//! `PreflightResultV1` / `AutomationOutcomeV1` validation (`docs/automations.md`).

pub mod binding;
pub mod capture;
pub mod schedule;
pub mod spec;

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub const AUTOMATION_SCHEMA_V1: &str = "cowboy.automation/v1";
pub const MAX_AUTOMATION_JSONC_BYTES: usize = 64 * 1024;
pub const MAX_PROMPT_FILE_BYTES: usize = 128 * 1024;
pub const MAX_CONTEXT_FILES: usize = 64;
pub const MAX_CONTEXT_BUNDLE_BYTES: usize = 512 * 1024;
pub const MAX_PREFLIGHT_RESULT_BYTES: usize = 16 * 1024;
pub const MAX_PREFLIGHT_PAYLOAD_BYTES: usize = 12 * 1024;
pub const MAX_PREFLIGHT_SUMMARY_CHARS: usize = 280;
pub const MAX_PREFLIGHT_JSON_DEPTH: usize = 6;
pub const MAX_OUTCOME_RAW_BYTES: usize = 16 * 1024;
pub const MAX_OUTCOME_HEADLINE_CHARS: usize = 140;
pub const MAX_OUTCOME_SUMMARY_BYTES: usize = 8 * 1024;
pub const MAX_OUTCOME_ARTIFACTS: usize = 16;
pub const MAX_ARTIFACT_LABEL_CHARS: usize = 120;
pub const MAX_ARTIFACT_TARGET_BYTES: usize = 1024;
pub const MAX_OUTCOME_JSON_DEPTH: usize = 8;
pub const MAX_USAGE_JSON_BYTES: usize = 4 * 1024;
pub const MAX_ERROR_DETAIL_BYTES: usize = 1024;
pub const QUIET_EXIT_CODE_MIN: i32 = 10;
pub const QUIET_EXIT_CODE_MAX: i32 = 63;

/// Validate an Automation slug (`^[a-z0-9][a-z0-9-]{0,62}$`).
#[must_use]
pub fn valid_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Validate a Cowboy duration literal such as `"5m"`, `"2h"`, `"14d"`, `"30s"`.
pub fn parse_duration_ms(raw: &str) -> Result<i64> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "duration cannot be empty");
    let Some(unit) = trimmed.chars().last() else {
        bail!("duration cannot be empty");
    };
    let digits = &trimmed[..trimmed.len() - unit.len_utf8()];
    let count: i64 = digits
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid duration `{raw}` (expected e.g. 30s, 5m, 2h, 7d)"))?;
    ensure!(count > 0, "duration `{raw}` must be positive");
    let unit_ms: i64 = match unit {
        's' => 1_000,
        'm' => 60_000,
        'h' => 3_600_000,
        'd' => 86_400_000,
        _ => bail!("invalid duration unit in `{raw}` (expected s, m, h, or d)"),
    };
    count
        .checked_mul(unit_ms)
        .ok_or_else(|| anyhow::anyhow!("duration `{raw}` overflows"))
}

/// Reject NUL bytes (`\0`) uniformly across SQLite and PostgreSQL persisted text fields.
pub fn reject_nul_bytes(field: &str, value: &str) -> Result<()> {
    ensure!(
        !value.contains('\0'),
        "field `{field}` contains forbidden NUL byte"
    );
    Ok(())
}

/// Server-resolved placement tuple bound into every staged revision digest and
/// stage idempotency hash (`docs/automations.md` §2.2, §4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedPlacementV1 {
    pub execution_machine_id: String,
    pub execution_machine_fingerprint: String,
    pub runtime_machine_id: String,
    pub runtime_machine_fingerprint: String,
    pub workspace_id: String,
    pub workspace_canonical_path: String,
    pub provider_id: String,
    pub provider_account_id: Option<String>,
    pub pinned_runtime_id: Option<String>,
    pub pinned_exec_sha256: Option<String>,
}

/// Compute the placement-bound revision `definition_digest` covering canonical
/// config, derived prompt, full context tree, and server-resolved placement.
#[must_use]
pub fn compute_placement_bound_definition_digest(
    bundle_definition_digest: &str,
    context_tree_digest: &str,
    placement: &ResolvedPlacementV1,
) -> String {
    let placement_json = serde_json::to_string(placement).unwrap_or_default();
    let mut h = Sha256::new();
    h.update(b"cowboy.automation.rev.v1\0");
    h.update(bundle_definition_digest.as_bytes());
    h.update(b"\0");
    h.update(context_tree_digest.as_bytes());
    h.update(b"\0");
    h.update(placement_json.as_bytes());
    let digest = h.finalize();
    let mut hex = String::with_capacity(7 + digest.len() * 2);
    hex.push_str("sha256:");
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Compute the deterministic idempotency hash for a `stage` operation binding
/// target automation slug/id, full canonical bundle, and resolved placement.
#[must_use]
pub fn compute_stage_request_hash(
    target_key: &str,
    bundle_definition_digest: &str,
    context_tree_digest: &str,
    placement: &ResolvedPlacementV1,
) -> String {
    let placement_json = serde_json::to_string(placement).unwrap_or_default();
    let mut h = Sha256::new();
    h.update(b"cowboy.automation.stage.v1\0");
    h.update(target_key.as_bytes());
    h.update(b"\0");
    h.update(bundle_definition_digest.as_bytes());
    h.update(b"\0");
    h.update(context_tree_digest.as_bytes());
    h.update(b"\0");
    h.update(placement_json.as_bytes());
    let digest = h.finalize();
    let mut hex = String::with_capacity(7 + digest.len() * 2);
    hex.push_str("sha256:");
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Compute a canonical lowercase `sha256:<hex>` digest.
#[must_use]
pub fn sha256_prefixed(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(7 + digest.len() * 2);
    hex.push_str("sha256:");
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Reject NUL bytes (`\0`), non-finite JSON numbers, and excessive nesting
/// identically for SQLite and PostgreSQL (`docs/automations.md` §5.2).
pub fn validate_json_value_bounds(value: &serde_json::Value, max_depth: usize) -> Result<()> {
    fn walk(value: &serde_json::Value, depth: usize, max_depth: usize) -> Result<()> {
        ensure!(
            depth <= max_depth,
            "JSON nesting depth exceeds maximum {max_depth}"
        );
        match value {
            serde_json::Value::Null | serde_json::Value::Bool(_) => Ok(()),
            serde_json::Value::Number(n) => {
                if let Some(f) = n.as_f64() {
                    ensure!(f.is_finite(), "non-finite JSON number rejected");
                }
                Ok(())
            }
            serde_json::Value::String(s) => {
                ensure!(!s.contains('\0'), "NUL byte rejected in JSON string");
                Ok(())
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    walk(item, depth + 1, max_depth)?;
                }
                Ok(())
            }
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    ensure!(!k.contains('\0'), "NUL byte rejected in JSON key");
                    walk(v, depth + 1, max_depth)?;
                }
                Ok(())
            }
        }
    }
    walk(value, 0, max_depth)
}

/// Closed preflight result payload read from the bounded preflight result FD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreflightResultV1 {
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_payload: Option<serde_json::Value>,
}

impl PreflightResultV1 {
    /// Parse and validate raw bytes with a hard pre-decode 16 KiB ceiling.
    pub fn parse_bounded(raw: &[u8]) -> Result<Self> {
        ensure!(
            raw.len() <= MAX_PREFLIGHT_RESULT_BYTES,
            "preflight result exceeds {MAX_PREFLIGHT_RESULT_BYTES} bytes"
        );
        ensure!(
            !raw.contains(&0),
            "preflight result contains forbidden NUL byte"
        );
        let text = std::str::from_utf8(raw)
            .map_err(|_| anyhow::anyhow!("preflight result is not valid UTF-8"))?;
        let raw_value: serde_json::Value = serde_json::from_str(text)
            .map_err(|err| anyhow::anyhow!("invalid preflight result JSON: {err}"))?;
        validate_json_value_bounds(&raw_value, MAX_PREFLIGHT_JSON_DEPTH)?;
        let parsed: Self = serde_json::from_value(raw_value)
            .map_err(|err| anyhow::anyhow!("invalid PreflightResultV1 schema: {err}"))?;
        if let Some(summary) = &parsed.summary {
            ensure!(
                summary.chars().count() <= MAX_PREFLIGHT_SUMMARY_CHARS,
                "preflight summary exceeds {MAX_PREFLIGHT_SUMMARY_CHARS} chars"
            );
            ensure!(
                !summary.contains('\0'),
                "preflight summary contains NUL byte"
            );
        }
        if let Some(payload) = &parsed.context_payload {
            ensure!(
                payload.is_object(),
                "preflight context_payload must be a JSON object"
            );
            let encoded = serde_json::to_vec(payload)?;
            ensure!(
                encoded.len() <= MAX_PREFLIGHT_PAYLOAD_BYTES,
                "preflight context_payload exceeds {MAX_PREFLIGHT_PAYLOAD_BYTES} bytes"
            );
        }
        Ok(parsed)
    }
}

/// Authoritative preflight disposition computed from the exhaustive precedence
/// table (`docs/automations.md` §5.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreflightDisposition {
    Quiet {
        summary: Option<String>,
    },
    Proceed {
        summary: Option<String>,
        context_payload: Option<serde_json::Value>,
    },
    Failed {
        code: &'static str,
        detail: String,
    },
}

/// Evaluate preflight process status and result FD using the exhaustive
/// failure-first precedence table.
#[must_use]
pub fn classify_preflight(
    cleanup_confirmed: bool,
    runner_error: Option<&str>,
    exit_code: Option<i32>,
    quiet_exit_code: i32,
    raw_result_fd: &[u8],
) -> PreflightDisposition {
    if !cleanup_confirmed {
        return PreflightDisposition::Failed {
            code: "preflight_cleanup_unconfirmed",
            detail: "preflight process cleanup was not confirmed".to_owned(),
        };
    }
    if let Some(err) = runner_error {
        return PreflightDisposition::Failed {
            code: "preflight_runner_error",
            detail: truncate_utf8_clean(err, MAX_ERROR_DETAIL_BYTES),
        };
    }
    let Some(code) = exit_code else {
        return PreflightDisposition::Failed {
            code: "preflight_terminated_by_signal",
            detail: "preflight terminated without a normal exit code".to_owned(),
        };
    };
    if code != 0 && code != quiet_exit_code {
        return PreflightDisposition::Failed {
            code: "preflight_exit_nonzero",
            detail: format!("preflight exited with status {code}"),
        };
    }
    let trimmed = raw_result_fd.trim_ascii();
    if trimmed.is_empty() {
        return if code == quiet_exit_code {
            PreflightDisposition::Quiet { summary: None }
        } else {
            PreflightDisposition::Proceed {
                summary: None,
                context_payload: None,
            }
        };
    }
    let parsed = match PreflightResultV1::parse_bounded(trimmed) {
        Ok(parsed) => parsed,
        Err(err) => {
            return PreflightDisposition::Failed {
                code: "invalid_preflight_result",
                detail: truncate_utf8_clean(&err.to_string(), MAX_ERROR_DETAIL_BYTES),
            };
        }
    };
    if code == quiet_exit_code {
        if parsed.changed {
            return PreflightDisposition::Failed {
                code: "invalid_preflight_result",
                detail: format!(
                    "preflight exited with quiet code {quiet_exit_code} but reported changed=true"
                ),
            };
        }
        return PreflightDisposition::Quiet {
            summary: parsed.summary,
        };
    }
    if !parsed.changed {
        PreflightDisposition::Quiet {
            summary: parsed.summary,
        }
    } else {
        PreflightDisposition::Proceed {
            summary: parsed.summary,
            context_payload: parsed.context_payload,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportedOutcomeKind {
    Quiet,
    Completed,
    NeedsAttention,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Url,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomeArtifactV1 {
    pub label: String,
    pub kind: ArtifactKind,
    pub target: String,
}

/// Closed `AutomationOutcomeV1` structured report accepted via native
/// `outputSchema` or `automations.report_outcome`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationOutcomeV1 {
    pub outcome: ReportedOutcomeKind,
    pub headline: String,
    #[serde(default)]
    pub summary_md: String,
    #[serde(default)]
    pub artifacts: Vec<OutcomeArtifactV1>,
}

impl AutomationOutcomeV1 {
    /// Enforce hard 16 KiB raw ceiling BEFORE JSON decode plus strict field,
    /// URL, relative-path, depth, and NUL bounds identically across SQLite & PG.
    pub fn parse_bounded(raw: &[u8]) -> Result<Self> {
        ensure!(
            raw.len() <= MAX_OUTCOME_RAW_BYTES,
            "AutomationOutcomeV1 payload exceeds {MAX_OUTCOME_RAW_BYTES} bytes"
        );
        ensure!(
            !raw.contains(&0),
            "AutomationOutcomeV1 contains forbidden NUL byte"
        );
        let text = std::str::from_utf8(raw)
            .map_err(|_| anyhow::anyhow!("AutomationOutcomeV1 is not valid UTF-8"))?;
        let raw_value: serde_json::Value = serde_json::from_str(text)
            .map_err(|err| anyhow::anyhow!("invalid AutomationOutcomeV1 JSON: {err}"))?;
        validate_json_value_bounds(&raw_value, MAX_OUTCOME_JSON_DEPTH)?;
        let parsed: Self = serde_json::from_value(raw_value)
            .map_err(|err| anyhow::anyhow!("invalid AutomationOutcomeV1 schema: {err}"))?;
        parsed.validate()?;
        Ok(parsed)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.headline.trim().is_empty()
                && self.headline.chars().count() <= MAX_OUTCOME_HEADLINE_CHARS
                && !self.headline.contains('\n')
                && !self.headline.contains('\r')
                && !self.headline.contains('\0'),
            "headline must be a non-empty single line <= {MAX_OUTCOME_HEADLINE_CHARS} chars"
        );
        ensure!(
            self.summary_md.len() <= MAX_OUTCOME_SUMMARY_BYTES && !self.summary_md.contains('\0'),
            "summary_md exceeds {MAX_OUTCOME_SUMMARY_BYTES} bytes or contains NUL"
        );
        ensure!(
            self.artifacts.len() <= MAX_OUTCOME_ARTIFACTS,
            "artifacts count exceeds {MAX_OUTCOME_ARTIFACTS}"
        );
        for artifact in &self.artifacts {
            ensure!(
                !artifact.label.trim().is_empty()
                    && artifact.label.chars().count() <= MAX_ARTIFACT_LABEL_CHARS
                    && !artifact.label.contains('\0'),
                "invalid artifact label"
            );
            ensure!(
                !artifact.target.is_empty()
                    && artifact.target.len() <= MAX_ARTIFACT_TARGET_BYTES
                    && !artifact.target.contains('\0')
                    && !artifact.target.bytes().any(|b| b < 0x20 || b == 0x7f),
                "invalid artifact target bounds or control characters"
            );
            match artifact.kind {
                ArtifactKind::Url => {
                    ensure!(
                        valid_https_artifact_url(&artifact.target),
                        "URL artifact must be a clean https:// URL without embedded credentials"
                    );
                }
                ArtifactKind::File => {
                    ensure!(
                        valid_relative_artifact_path(&artifact.target),
                        "file artifact target must be a safe relative path under the run artifacts root"
                    );
                }
            }
        }
        Ok(())
    }
}

#[must_use]
pub fn valid_https_artifact_url(raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix("https://") else {
        return false;
    };
    if rest.is_empty() || rest.starts_with('/') {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    !raw.chars().any(char::is_whitespace)
}

#[must_use]
pub fn valid_relative_artifact_path(raw: &str) -> bool {
    if raw.is_empty() || raw.starts_with('/') || raw.contains('\\') || raw.contains('\0') {
        return false;
    }
    raw.split('/')
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// Strip NUL bytes and truncate cleanly on a UTF-8 char boundary for bounded
/// persistence on both SQLite and PostgreSQL.
#[must_use]
pub fn truncate_utf8_clean(input: &str, max_bytes: usize) -> String {
    let cleaned: String = input.chars().filter(|c| *c != '\0').collect();
    if cleaned.len() <= max_bytes {
        return cleaned;
    }
    let mut end = max_bytes;
    while end > 0 && !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    cleaned[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_precedence_is_exhaustive_and_failure_first() {
        assert!(matches!(
            classify_preflight(false, None, Some(10), 10, b""),
            PreflightDisposition::Failed {
                code: "preflight_cleanup_unconfirmed",
                ..
            }
        ));
        assert!(matches!(
            classify_preflight(true, Some("oom"), Some(0), 10, br#"{"changed":false}"#),
            PreflightDisposition::Failed {
                code: "preflight_runner_error",
                ..
            }
        ));
        assert!(matches!(
            classify_preflight(true, None, Some(1), 10, br#"{"changed":false}"#),
            PreflightDisposition::Failed {
                code: "preflight_exit_nonzero",
                ..
            }
        ));
        assert!(matches!(
            classify_preflight(true, None, Some(10), 10, br#"{"changed":true}"#),
            PreflightDisposition::Failed {
                code: "invalid_preflight_result",
                ..
            }
        ));
        assert!(matches!(
            classify_preflight(true, None, Some(10), 10, b"{malformed"),
            PreflightDisposition::Failed {
                code: "invalid_preflight_result",
                ..
            }
        ));
        assert!(matches!(
            classify_preflight(true, None, Some(0), 10, b"{malformed"),
            PreflightDisposition::Failed {
                code: "invalid_preflight_result",
                ..
            }
        ));
        assert_eq!(
            classify_preflight(true, None, Some(10), 10, b""),
            PreflightDisposition::Quiet { summary: None }
        );
        assert_eq!(
            classify_preflight(
                true,
                None,
                Some(0),
                10,
                br#"{"changed":false,"summary":"none"}"#
            ),
            PreflightDisposition::Quiet {
                summary: Some("none".to_owned())
            }
        );
        assert_eq!(
            classify_preflight(true, None, Some(0), 10, b""),
            PreflightDisposition::Proceed {
                summary: None,
                context_payload: None
            }
        );
    }

    #[test]
    fn outcome_rejects_oversized_nul_and_unsafe_urls() {
        let huge = vec![b'a'; MAX_OUTCOME_RAW_BYTES + 1];
        assert!(AutomationOutcomeV1::parse_bounded(&huge).is_err());

        let with_nul = br#"{"outcome":"completed","headline":"ok\u0000"}"#;
        assert!(AutomationOutcomeV1::parse_bounded(with_nul).is_err());

        let js_url = br#"{"outcome":"completed","headline":"ok","artifacts":[{"label":"x","kind":"url","target":"javascript:alert(1)"}]}"#;
        assert!(AutomationOutcomeV1::parse_bounded(js_url).is_err());

        let creds_url = br#"{"outcome":"completed","headline":"ok","artifacts":[{"label":"x","kind":"url","target":"https://user:pass@example.com/a"}]}"#;
        assert!(AutomationOutcomeV1::parse_bounded(creds_url).is_err());

        let traversal = br#"{"outcome":"completed","headline":"ok","artifacts":[{"label":"x","kind":"file","target":"../secret"}]}"#;
        assert!(AutomationOutcomeV1::parse_bounded(traversal).is_err());

        let ok = br###"{"outcome":"completed","headline":"Daily ready","summary_md":"## News","artifacts":[{"label":"Open in LiveView","kind":"url","target":"https://liveview.example/daily/2026-12-02"},{"label":"Summary","kind":"file","target":"reports/daily.md"}]}"###;
        assert!(AutomationOutcomeV1::parse_bounded(ok).is_ok());
    }

    #[test]
    fn parse_duration_rejects_multibyte_utf8_without_panicking() {
        assert!(parse_duration_ms("5秒").is_err());
        assert!(parse_duration_ms("🚀").is_err());
        assert_eq!(parse_duration_ms("15m").unwrap(), 900_000);
    }

    #[test]
    fn placement_bound_digests_change_when_placement_changes() {
        let mut p1 = ResolvedPlacementV1 {
            execution_machine_id: "hawk".into(),
            execution_machine_fingerprint: "sha256:aaa".into(),
            runtime_machine_id: "ovh".into(),
            runtime_machine_fingerprint: "sha256:bbb".into(),
            workspace_id: "cowboy".into(),
            workspace_canonical_path: "/home/draven/columbus/projects/cowboy".into(),
            provider_id: "codex".into(),
            provider_account_id: None,
            pinned_runtime_id: None,
            pinned_exec_sha256: None,
        };
        let d1 = compute_placement_bound_definition_digest("sha256:def", "sha256:tree", &p1);
        let r1 = compute_stage_request_hash("slug", "sha256:def", "sha256:tree", &p1);
        p1.workspace_canonical_path = "/srv/other".into();
        let d2 = compute_placement_bound_definition_digest("sha256:def", "sha256:tree", &p1);
        let r2 = compute_stage_request_hash("slug", "sha256:def", "sha256:tree", &p1);
        assert_ne!(d1, d2);
        assert_ne!(r1, r2);
    }
}

#[test]
fn snapshot_digest_covers_execution_parameters() {
    use binding::AutomationBindingV1 as Snapshot;
    let raw = r#"{
  "schema": 1,
  "owner_user_id": "élise",
  "automation_id": "a",
  "revision_id": "r",
  "agent_id": "g",
  "agent_revision": 1,
  "runtime": "codex",
  "backend_id": "codex.openai",
  "account_id": "acct-1",
  "placement": {
    "execution_machine_id": "hawk",
    "execution_machine_fingerprint": "fp",
    "runtime_machine_id": "hawk",
    "runtime_machine_fingerprint": "fp",
    "workspace_id": "ws",
    "workspace_canonical_path": "/srv/入力",
    "provider_id": "codex",
    "provider_account_id": "acct-1",
    "pinned_runtime_id": null,
    "pinned_exec_sha256": null
  },
  "model": null,
  "effort": null,
  "preset": null,
  "tools": [],
  "mcp_bindings": [],
  "skills": [],
  "constraints": {},
  "execution_profile": "read_only_offline",
  "read_confinement": "strict_inputs",
  "session_mode": "fresh_isolated"
}"#;
    let legacy = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let expected = (
        "sha256:b7b3dc75a294f1707c16559ac98f2131bd4068208c6eb7e4e18d9189782ad6d2".to_owned(),
        "v2:sha256:0c3b58ba800f8a6a3d934c3764c515b80797e4cb52a8d0144db13e424260fbe3".to_owned(),
    );
    let snapshot = Snapshot::parse(raw).unwrap();
    assert_eq!(snapshot.digests(legacy).unwrap(), expected);
    let mut value = serde_json::to_value(snapshot).unwrap();
    value.sort_all_objects();
    assert_eq!(
        Snapshot::parse(&value.to_string())
            .unwrap()
            .digests(legacy)
            .unwrap(),
        expected
    );
    for key in value.as_object().unwrap().keys() {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(Snapshot::parse(&missing.to_string()).is_err(), "{key}");
        let mut changed = value.clone();
        changed[key] = serde_json::json!("other");
        if let Ok(binding) = Snapshot::parse(&changed.to_string()) {
            assert_ne!(binding.digests(legacy).unwrap(), expected);
        }
    }
    assert!(Snapshot::parse(&raw.replacen('{', r#"{"schema":1,"#, 1)).is_err());
}
