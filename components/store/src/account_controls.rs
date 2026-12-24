//! Account controls of named-only Providers (Antigravity): the durable
//! per-account state and the transitions backend signals cause
//! (`docs/antigravity-real-accounts-design.md`, "Account controls", "Kill
//! switch and logout" and "Revision 5 simplification").
//!
//! This module is pure policy over the stored records; the Controller's
//! dispatcher, reconciler and owner actions apply it. Nothing here reads
//! model text: a turn ending is classified only from the proxy's closed
//! refusal and violation codes. Several sessions of one account run
//! concurrently ("Revision 6"); no turn is reserved or settled, and a signal
//! of any of them moves the one account state.

use serde::{Deserialize, Serialize};

pub mod claude_hold;
pub mod claude_refusal;
pub mod outage;
pub mod quota_hold;
pub mod transition;

/// The proxy's JSON-RPC error prefix of a backend refusal (`proxy.mjs`).
pub const REFUSAL_PREFIX: &str = "antigravity_backend_refusal:";
/// The proxy's JSON-RPC error prefix of a built-in tool that executed.
pub const VIOLATION_PREFIX: &str = "antigravity_policy_violation:";
/// The proxy's JSON-RPC error prefix of a prompt `agy` refused before
/// dispatching it: its log proves nothing reached the backend.
pub const PROMPT_REJECTED_PREFIX: &str = "antigravity_prompt_rejected:";
/// The proxy's JSON-RPC error prefix of a non-refusal backend step failure
/// that terminated `agy`'s executor while `agy` answered `end_turn`.
pub const STEP_FAILED_PREFIX: &str = "antigravity_step_failed:";
/// The backend class the proxy reports beside a prompt rejection.
const NOT_DISPATCHED: &str = "not_dispatched";
/// The prompt rejections the proxy may report (`LOCAL_REJECTIONS`).
const PROMPT_REJECTION_CODES: [&str; 1] = ["image_answer"];
/// How long a rate limit holds when the backend gave no reset time.
pub const DEFAULT_RATE_LIMIT_MS: i64 = 60 * 60 * 1000;
/// The reason prefix of a rate limit that holds for one model quota group
/// (`rate_limited:<group>`); a bare `rate_limited` holds account-wide.
pub const RATE_LIMIT_SCOPE_PREFIX: &str = "rate_limited:";
/// The quota group of Gemini models.
pub const GEMINI_GROUP: &str = "gemini";
/// The quota group of third-party (Claude and GPT) models.
pub const CLAUDE_GPT_GROUP: &str = "claude_gpt";
/// The separate quota group of Antigravity Argon models.
pub const ARGON_GROUP: &str = "argon";
/// Bucket size used to quantize outage reset timestamps into a canonical epoch.
pub const OUTAGE_RESET_BUCKET_MS: i64 = 5 * 60 * 1_000;
/// Maximum reset-time delta across evidence sources (cached usage vs account
/// controls) that still reconciles to one physical outage (±10 minutes).
pub const OUTAGE_RECONCILE_TOLERANCE_MS: i64 = 10 * 60 * 1_000;

/// Whether a session's native conversation may survive a re-login of the
/// same account: a named-only Provider's account sandbox keeps one
/// persistent home across credential generations on its Machine (R3-13).
/// Every other native Provider signs each generation into its own home,
/// where the old ID does not exist. The durable transition additionally
/// keeps it only on the same Machine and the same signed Provider generation
/// (`native_admission`), so a historical home of another generation never
/// resumes a conversation it does not hold.
#[must_use]
pub fn keeps_conversation_across_sign_ins(provider: &str) -> bool {
    crate::provider_account::named_only(provider)
}

impl crate::model::SessionMeta {
    /// A dormant session awaiting native readmission still holds a native
    /// conversation its new credential generation cannot resume.
    #[must_use]
    pub fn discards_conversation_on_readmission(&self) -> bool {
        self.agent_session_id.is_some() && !keeps_conversation_across_sign_ins(&self.provider)
    }
}

/// The durable state of one account. Anything but `Ok` parks every queue of
/// the account; `Suspended`, `Blocked` and a detected policy violation also
/// stop its units on every Machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    Ok,
    VerificationRequired,
    LocationUnsupported,
    RateLimited,
    Suspended,
    Blocked,
    UnknownRefusal,
    NeedsAttention,
}

impl AccountState {
    pub const ALL: [Self; 8] = [
        Self::Ok,
        Self::VerificationRequired,
        Self::LocationUnsupported,
        Self::RateLimited,
        Self::Suspended,
        Self::Blocked,
        Self::UnknownRefusal,
        Self::NeedsAttention,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::VerificationRequired => "verification_required",
            Self::LocationUnsupported => "location_unsupported",
            Self::RateLimited => "rate_limited",
            Self::Suspended => "suspended",
            Self::Blocked => "blocked",
            Self::UnknownRefusal => "unknown_refusal",
            Self::NeedsAttention => "needs_attention",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == value)
    }

    /// The state a proxy backend class settles the account in.
    #[must_use]
    pub fn from_backend_class(class: &str) -> Self {
        match class {
            "ok" => Self::Ok,
            "verification_required" => Self::VerificationRequired,
            "location_unsupported" => Self::LocationUnsupported,
            "rate_limited" => Self::RateLimited,
            "suspended" => Self::Suspended,
            // Any class this Controller does not know is not proof of success.
            _ => Self::UnknownRefusal,
        }
    }

    /// An automatic transition (a backend signal) never replaces a more
    /// severe state; only the owner lowers one.
    #[must_use]
    pub const fn severity(self) -> u8 {
        match self {
            Self::Ok => 0,
            Self::RateLimited => 1,
            Self::VerificationRequired | Self::LocationUnsupported => 2,
            Self::UnknownRefusal => 3,
            Self::NeedsAttention => 4,
            Self::Suspended => 5,
            Self::Blocked => 6,
        }
    }

    /// Whether entering this state stops the account's units. A policy
    /// violation enters `NeedsAttention` and stops them too.
    #[must_use]
    pub const fn stops_units(self) -> bool {
        matches!(self, Self::Suspended | Self::Blocked | Self::NeedsAttention)
    }

    /// Whether nothing at all is asked of the Provider for the account, not even a
    /// usage reading (owner's decision of 2026-12-24).
    #[must_use]
    pub const fn stops_usage(self) -> bool {
        matches!(self, Self::VerificationRequired | Self::Suspended)
    }

    /// Whether a due automatic reset waits. A rate limit is what a reset is for;
    /// every other refusal, and one that is added later, keeps it back.
    #[must_use]
    pub const fn stops_scheduled_resets(self) -> bool {
        !matches!(self, Self::Ok | Self::RateLimited)
    }

    /// The owner-facing explanation of a parked queue.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Ok => "ready",
            Self::VerificationRequired => "Google asks to verify this Antigravity account",
            Self::LocationUnsupported => {
                "Google refused this Antigravity account from the runtime Machine's location"
            }
            Self::RateLimited => "this Antigravity account is rate-limited",
            Self::Suspended => "Google reported this Antigravity account as suspended",
            Self::Blocked => "this Antigravity account is blocked by its owner",
            Self::UnknownRefusal => "Google's outcome of the last turn could not be proven",
            Self::NeedsAttention => "this Antigravity account needs the owner's attention",
        }
    }

    /// Provider-aware explanation of a parked queue; preserves exact
    /// Antigravity wording while giving neutral text for other account-controlled
    /// Providers (such as named Claude Code accounts).
    #[must_use]
    pub fn describe_for(self, provider: &str) -> &'static str {
        if provider == "antigravity" {
            return self.describe();
        }
        match self {
            Self::Ok => "ready",
            Self::Blocked => "this account is blocked by its owner",
            Self::NeedsAttention => "this account needs the owner's attention",
            Self::Suspended => "this account is suspended",
            Self::RateLimited => "this account is rate-limited",
            Self::VerificationRequired => "this account requires verification",
            Self::LocationUnsupported => "this account is unavailable from this Machine's location",
            Self::UnknownRefusal => "this account's last refusal could not be classified",
        }
    }
}

/// One account's durable control record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Control {
    pub account_id: String,
    pub owner_user_id: String,
    pub provider_id: String,
    pub state: AccountState,
    /// Bounded machine-readable reason (a refusal class, violation tool or
    /// owner action); never model text.
    pub reason: String,
    /// The end of a rate limit.
    pub until_ms: Option<i64>,
    pub updated_at_ms: i64,
    pub revision: i64,
}

impl Control {
    /// Whether this is a rate limit whose end has passed.
    #[must_use]
    pub fn rate_limit_ended(&self, now_ms: i64) -> bool {
        self.state == AccountState::RateLimited
            && self.until_ms.is_some_and(|until| until <= now_ms)
    }
}

/// A Machine fence the Controller owes the account's daemon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FenceState {
    Pending,
    Confirmed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fence {
    pub account_id: String,
    pub machine_id: String,
    pub action: crate::provider_account::AccountFenceAction,
    pub operation_id: String,
    pub state: FenceState,
    pub detail: String,
    pub updated_at_ms: i64,
}

/// The idempotent operation ID of one fence: derived from the control
/// revision that requested it, so a retry repeats the same request.
#[must_use]
pub fn fence_operation_id(
    account_id: &str,
    machine_id: &str,
    action: crate::provider_account::AccountFenceAction,
    revision: i64,
) -> String {
    use sha2::Digest as _;
    let scope = serde_json::to_vec(&(account_id, machine_id, action, revision))
        .expect("fence scope serializes");
    let digest = sha2::Sha256::digest(scope);
    let mut id = String::from("account-fence-");
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// Revisions [`fence_revision`] searches below the current control revision.
const FENCE_REVISION_SEARCH: i64 = 4096;

/// The control revision that requested `fence`: the revision whose derived
/// operation ID is the fence's own, at or below `current` (the account's
/// control revision now). The daemon orders fence operations by it, so a
/// fence must carry exactly its originating revision, never a later one: a
/// later revision may have written another fence of the opposite action,
/// and two operations at one revision conflict.
#[must_use]
pub fn fence_revision(fence: &Fence, current: i64) -> Option<u64> {
    let lowest = current.saturating_sub(FENCE_REVISION_SEARCH).max(1);
    (lowest..=current)
        .rev()
        .find(|&revision| {
            fence_operation_id(&fence.account_id, &fence.machine_id, fence.action, revision)
                == fence.operation_id
        })
        .and_then(|revision| u64::try_from(revision).ok())
}

/// Minimum Antigravity Provider release that enforces M2 Orchestrator
/// turn-bound attribution and child-subagent safety (`docs/antigravity-d3-background-commands.md` §7).
pub const M2_ORCHESTRATOR_SAFE_RELEASE: &str = "0.2.54";

/// Whether `model` is an Antigravity Orchestrator model (`gemini-pro-orchestrator*`, etc.).
#[must_use]
pub fn is_orchestrator_model(model: &str) -> bool {
    model.trim().to_ascii_lowercase().contains("orchestrator")
}

/// Strict `major.minor.patch` comparison against [`M2_ORCHESTRATOR_SAFE_RELEASE`].
/// Empty or unparseable versions fail closed (`false`).
#[must_use]
pub fn release_supports_m2_orchestrator(provider_version: &str) -> bool {
    fn parse_triplet(v: &str) -> Option<(u64, u64, u64)> {
        let mut parts = v.trim().split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = parts.next()?.parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some((major, minor, patch))
    }
    let Some(actual) = parse_triplet(provider_version) else {
        return false;
    };
    let Some(min) = parse_triplet(M2_ORCHESTRATOR_SAFE_RELEASE) else {
        return false;
    };
    actual >= min
}

/// Whether `grants` (`accounts.antigravity_orchestrator_grants`) explicitly
/// accepts `(account_id, agy_build)` (`"<account_id>@<agy_build>"`).
#[must_use]
pub fn orchestrator_grant_matches(grants: &[String], account_id: &str, agy_build: &str) -> bool {
    let account_id = account_id.trim();
    let agy_build = agy_build.trim();
    if account_id.is_empty() || agy_build.is_empty() {
        return false;
    }
    let expected = format!("{account_id}@{agy_build}");
    grants.iter().any(|entry| entry.trim() == expected)
}

/// The quota group a model draws on. Antigravity meters Gemini models and
/// third-party (Claude and GPT) models in separate quotas of one account, so
/// a rate limit of one group leaves the other usable. `None` for a model of
/// no known group, whose rate limit holds account-wide.
#[must_use]
pub fn quota_group(model: &str) -> Option<&'static str> {
    let model = model.trim().to_ascii_lowercase();
    // Pro's Argon models draw on a separate "Gemini 4 Argon" quota, and
    // Orchestrator models can route across heterogeneous sub-models; neither
    // belongs to a narrow quota group, so both hold account-wide (`None`).
    if model.contains("argon") || model.contains("orchestrator") {
        None
    } else if model.starts_with("gemini") {
        Some(GEMINI_GROUP)
    } else if model.starts_with("claude") || model.starts_with("gpt") {
        Some(CLAUDE_GPT_GROUP)
    } else {
        None
    }
}

/// The quota group a usage bucket meters, from its `limitName` ("Gemini
/// Models", "Claude and GPT models"). Other buckets (Pro's separate "Gemini 4
/// Argon") belong to no group.
fn bucket_group(limit_name: &str) -> Option<&'static str> {
    let name = limit_name.trim().to_ascii_lowercase();
    if name == "gemini models" {
        Some(GEMINI_GROUP)
    } else if name.contains("claude") || name.contains("gpt") {
        Some(CLAUDE_GPT_GROUP)
    } else {
        None
    }
}

/// Whether a rate limit or quota hold of `scope` (`None`: account-wide)
/// applies to a session drawing on `quota_group` (`None`: unknown group,
/// which conservatively matches every hold).
#[must_use]
pub fn rate_limit_applies(scope: Option<&str>, quota_group: Option<&str>) -> bool {
    !scope
        .zip(quota_group)
        .is_some_and(|(scope, group)| scope != group)
}

/// The quota group a cached usage bucket meters (`None`: account-wide).
/// Only Antigravity meters separate model quota groups inside one account;
/// other providers' windows apply account-wide.
#[must_use]
pub fn usage_bucket_scope(
    provider_id: &str,
    bucket_id: &str,
    limit_name: Option<&str>,
) -> Option<&'static str> {
    if provider_id != "antigravity" {
        return None;
    }
    let classify = |raw: &str| {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.is_empty() {
            None
        } else if lower.contains("argon") {
            Some(ARGON_GROUP)
        } else if let Some(group) = bucket_group(&lower) {
            Some(group)
        } else if lower.contains("gemini") {
            Some(GEMINI_GROUP)
        } else if lower.contains("claude_gpt") || lower.starts_with("3p") {
            Some(CLAUDE_GPT_GROUP)
        } else {
            None
        }
    };
    limit_name
        .and_then(classify)
        .or_else(|| classify(bucket_id))
}

/// Closed custody family identifier matching the Supervisor switching policy.
#[must_use]
pub fn custody_family(provider_id: &str) -> &'static str {
    match provider_id.trim() {
        "claude-code" | "matrix-pi-anthropic" | "anthropic" => "anthropic",
        "antigravity" => "antigravity",
        "codex" | "openai" => "openai",
        "openai-api" | "openai_api" | "matrix-pi-openai" => "openai-api",
        "deepseek" | "deepseek-harness" | "matrix-pi-deepseek" | "claude-deepseek"
        | "codex-deepseek" => "deepseek",
        "google-api" | "google_api" | "gemini-api" | "matrix-pi-gemini" => "google-api",
        "xai" | "grok" => "xai",
        _ => "other",
    }
}

/// Normalize a quota-group or window label into one canonical group token so
/// cached usage and account-control holds collapse to one outage identity.
#[must_use]
pub fn normalize_quota_group(raw: Option<&str>) -> String {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return "all".to_owned();
    };
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("argon") {
        return ARGON_GROUP.to_owned();
    }
    if lower.contains("gemini") {
        return GEMINI_GROUP.to_owned();
    }
    if lower.contains("claude_gpt")
        || lower.starts_with("3p")
        || (lower.contains("claude") && lower.contains("gpt"))
    {
        return CLAUDE_GPT_GROUP.to_owned();
    }
    if lower.contains("five_hour")
        || lower == "5h"
        || lower == "primary"
        || lower.ends_with("-primary")
    {
        return "short".to_owned();
    }
    if lower.contains("seven_day")
        || lower.contains("weekly")
        || lower == "secondary"
        || lower.ends_with("-secondary")
    {
        return "weekly".to_owned();
    }
    lower
}

/// Canonical durable outage cause key shared by cached usage and enforced
/// account controls: `outage:<custody_family>:<account_id>:<normalized_group>`.
#[must_use]
pub fn canonical_outage_cause_id(
    provider_id: &str,
    account_id: &str,
    quota_group: Option<&str>,
) -> String {
    format!(
        "outage:{}:{account_id}:{}",
        custody_family(provider_id),
        normalize_quota_group(quota_group)
    )
}

/// Canonical outage epoch quantized to 5-minute reset buckets (`r<ms>`), or
/// `runknown` when no reset time is known.
#[must_use]
pub fn canonical_outage_epoch(reset_at_ms: Option<i64>) -> String {
    match reset_at_ms.filter(|&ts| ts > 0) {
        Some(ts) => {
            let bucket = ts.saturating_add(OUTAGE_RESET_BUCKET_MS / 2) / OUTAGE_RESET_BUCKET_MS
                * OUTAGE_RESET_BUCKET_MS;
            format!("r{bucket}")
        }
        None => "runknown".to_owned(),
    }
}

/// Parse `outage:<custody_family>:<account_id>:<normalized_group>`.
#[must_use]
pub fn parse_outage_cause_id(cause_id: &str) -> Option<(&str, &str, &str)> {
    let rest = cause_id.strip_prefix("outage:")?;
    let (family, after_family) = rest.split_once(':')?;
    let (account_id, group) = after_family.rsplit_once(':')?;
    (!family.is_empty() && !account_id.is_empty() && !group.is_empty())
        .then_some((family, account_id, group))
}

/// Parse a bucketed epoch `r<ms>` into its timestamp; `None` for `runknown`.
#[must_use]
pub fn parse_outage_epoch_ms(epoch: &str) -> Option<i64> {
    epoch
        .strip_prefix('r')
        .and_then(|digits| digits.parse::<i64>().ok())
        .filter(|&ts| ts > 0)
}

/// Whether two normalized quota groups describe the same physical outage on
/// `family`. Single-group providers reconcile `"all"` with `"short"`/`"weekly"`,
/// while Antigravity keeps `"gemini"` and `"claude_gpt"` strictly distinct.
#[must_use]
pub fn outage_groups_compatible(family: &str, left: &str, right: &str) -> bool {
    left == right || (family != "antigravity" && (left == "all" || right == "all"))
}

/// Whether two `(cause_id, cause_epoch, reset_at_ms)` tuples describe the same
/// active physical outage (exact match, or same `(family, account, compatible
/// group)` with resets within ±10 minutes or unknown on either side).
#[must_use]
pub fn outage_keys_reconcile(
    left_cause_id: &str,
    left_epoch: &str,
    left_reset_ms: Option<i64>,
    right_cause_id: &str,
    right_epoch: &str,
    right_reset_ms: Option<i64>,
) -> bool {
    if left_cause_id == right_cause_id && left_epoch == right_epoch {
        return true;
    }
    let Some((l_fam, l_acct, l_group)) = parse_outage_cause_id(left_cause_id) else {
        return false;
    };
    let Some((r_fam, r_acct, r_group)) = parse_outage_cause_id(right_cause_id) else {
        return false;
    };
    if l_fam != r_fam || l_acct != r_acct || !outage_groups_compatible(l_fam, l_group, r_group) {
        return false;
    }
    let l_ts = left_reset_ms.or_else(|| parse_outage_epoch_ms(left_epoch));
    let r_ts = right_reset_ms.or_else(|| parse_outage_epoch_ms(right_epoch));
    match (l_ts, r_ts) {
        (Some(a), Some(b)) => a.abs_diff(b) <= OUTAGE_RECONCILE_TOLERANCE_MS.unsigned_abs(),
        _ => true,
    }
}

/// The quota group a rate limit's reason holds for; `None` account-wide.
#[must_use]
pub fn rate_limit_scope(reason: &str) -> Option<&str> {
    reason
        .strip_prefix(RATE_LIMIT_SCOPE_PREFIX)
        .filter(|group| !group.is_empty())
}

/// The reason of a rate limit of `group` (`None`: account-wide).
#[must_use]
pub fn rate_limit_reason(group: Option<&str>) -> String {
    group.map_or_else(
        || AccountState::RateLimited.as_str().to_owned(),
        |group| format!("{RATE_LIMIT_SCOPE_PREFIX}{group}"),
    )
}

/// When an exhausted quota group resets, from the account's usage
/// observation (`rate_limits.rateLimitsByLimitId`): the latest reset still
/// ahead of `now_ms` among the group's exhausted windows (a used-up weekly
/// window outlasts the five-hour one). `None` when the observation shows no
/// exhausted window of the group, for example because it predates the
/// refusal.
#[must_use]
pub fn group_reset_ms(rate_limits: &serde_json::Value, group: &str, now_ms: i64) -> Option<i64> {
    rate_limits
        .get("rateLimitsByLimitId")?
        .as_object()?
        .values()
        .filter(|bucket| {
            bucket
                .get("limitName")
                .and_then(serde_json::Value::as_str)
                .and_then(bucket_group)
                == Some(group)
        })
        .filter_map(|bucket| {
            let primary = bucket.get("primary")?;
            let used = primary.get("usedPercent")?.as_f64()?;
            let resets = primary.get("resetsAt")?.as_f64()?;
            // A reset beyond the longest quota window is not believed: the
            // limit then holds its default hour instead of indefinitely.
            let latest = now_ms.saturating_add(MAX_QUOTA_RESET_MS);
            #[allow(clippy::cast_precision_loss)]
            let plausible = resets.is_finite() && resets * 1000.0 <= latest as f64;
            #[allow(clippy::cast_possible_truncation)]
            let resets_ms = (resets * 1000.0) as i64;
            (used >= 100.0 && plausible && resets_ms > now_ms).then_some(resets_ms)
        })
        .max()
}

/// The longest wait a usage reset may set: Antigravity's longest window is
/// weekly, with a day of slack.
pub const MAX_QUOTA_RESET_MS: i64 = 8 * 24 * 60 * 60 * 1000;

/// The hold an ended rate limit of `scope` still needs by the account's
/// usage observation: its quota group's exhausted windows, or for an
/// account-wide limit each group's (both: account-wide until the first
/// resets; one: that group only). `None` resumes the account.
#[must_use]
pub fn hold_after_expiry(
    scope: Option<&str>,
    rate_limits: Option<&serde_json::Value>,
    now_ms: i64,
) -> Option<(String, i64)> {
    let limits = rate_limits?;
    let reset = |group| group_reset_ms(limits, group, now_ms);
    match scope {
        Some(group) => reset(group).map(|until| (rate_limit_reason(Some(group)), until)),
        None => match (reset(GEMINI_GROUP), reset(CLAUDE_GPT_GROUP)) {
            (Some(gemini), Some(claude)) => Some((rate_limit_reason(None), gemini.min(claude))),
            (Some(gemini), None) => Some((rate_limit_reason(Some(GEMINI_GROUP)), gemini)),
            (None, Some(claude)) => Some((rate_limit_reason(Some(CLAUDE_GPT_GROUP)), claude)),
            (None, None) => None,
        },
    }
}

/// The reason and end of a rate limit raised over the current one. A limit
/// that is still running and holds for another quota group (or the whole
/// account) widens to account-wide: both groups refused. The later end wins.
#[must_use]
pub fn merge_rate_limit(
    current: (&str, Option<i64>),
    next: (&str, Option<i64>),
    now_ms: i64,
) -> (String, Option<i64>) {
    let running = current.1.is_none_or(|until| until > now_ms);
    if !running {
        return (next.0.to_owned(), next.1);
    }
    let current_scope = rate_limit_scope(current.0);
    let scope = (current_scope == rate_limit_scope(next.0))
        .then_some(current_scope)
        .flatten();
    let until = current.1.zip(next.1).map(|(a, b)| a.max(b));
    (rate_limit_reason(scope), until)
}

/// The owner-facing explanation of a running rate limit of `scope`.
fn describe_rate_limit(scope: Option<&str>) -> String {
    match scope {
        Some(GEMINI_GROUP) => "this Antigravity account's Gemini quota is rate-limited".into(),
        Some(CLAUDE_GPT_GROUP) => {
            "this Antigravity account's Claude and GPT quota is rate-limited".into()
        }
        _ => AccountState::RateLimited.describe().into(),
    }
}

/// The visible wait of a dispatch a limit of `scope` holds until `until_ms`.
pub fn rate_limit_wait(scope: Option<&str>, until_ms: i64) -> String {
    format!(
        "{} until {}",
        describe_rate_limit(scope),
        format_utc(until_ms)
    )
}

/// What a dispatch of an account's prompt may do now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gate {
    Proceed {
        /// A rate limit or quota hold ended: this dispatch settles it against
        /// the account's usage before it is sent.
        clears_rate_limit: bool,
    },
    Park(String),
}

/// Everything the dispatch gate decides on.
#[derive(Clone, Copy, Debug)]
pub struct GateInput<'a> {
    pub admitted: bool,
    pub control: Option<&'a Control>,
    /// The quota group of the model the session's next turn uses
    /// ([`quota_group`]); `None` when unknown, which a scoped rate limit
    /// parks like an account-wide one.
    pub quota_group: Option<&'a str>,
    pub now_ms: i64,
}

/// The dispatch gate of one prompt by the account's durable record alone.
/// [`quota_hold::gate`] decides instead while the account's holds are known.
#[must_use]
pub fn gate(input: &GateInput<'_>) -> Gate {
    if !input.admitted {
        return Gate::Park(
            "this Antigravity account is not admitted (accounts.antigravity_admitted)".into(),
        );
    }
    let mut clears_rate_limit = false;
    if let Some(control) = input.control {
        match control.state {
            AccountState::Ok => {}
            AccountState::RateLimited => {
                let until = control.until_ms.unwrap_or(i64::MAX);
                if input.now_ms >= until {
                    clears_rate_limit = true;
                } else {
                    // A limit of one quota group holds only for sessions of
                    // that group; another group's session proceeds and leaves
                    // the running limit in place.
                    let scope = rate_limit_scope(&control.reason);
                    if rate_limit_applies(scope, input.quota_group) {
                        return Gate::Park(rate_limit_wait(scope, until));
                    }
                }
            }
            state => {
                let hold = claude_hold::describe(&control.reason)
                    .filter(|_| state == AccountState::VerificationRequired);
                let text = hold.unwrap_or_else(|| state.describe_for(&control.provider_id));
                return Gate::Park(text.into());
            }
        }
    }
    Gate::Proceed { clears_rate_limit }
}

/// A worker revival of a named-only session: admitted, not rate-limited
/// account-wide beyond its end, and otherwise `ok`. A running limit of one
/// quota group admits every revival: a launch sends no prompt, and a session
/// must be able to apply a switch to the other group (the dispatch gate
/// still holds its prompts).
pub fn revival_allowed(
    admitted: bool,
    control: Option<&Control>,
    now_ms: i64,
) -> Result<(), String> {
    let scoped = control.is_some_and(|control| {
        control.state == AccountState::RateLimited && rate_limit_scope(&control.reason).is_some()
    });
    match gate(&GateInput {
        admitted,
        control: control.filter(|_| !scoped),
        quota_group: None,
        now_ms,
    }) {
        Gate::Proceed { .. } => Ok(()),
        Gate::Park(reason) => Err(reason),
    }
}

/// What a turn ending says about its account (the proxy's structured
/// result, `docs/antigravity-real-accounts-design.md`, "Revision 5").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    /// A normal ending, the proxy settled the backend evidence `ok`, or it
    /// proved `agy` refused the prompt before dispatching it.
    None,
    /// The proxy settled a refusal class.
    Refused(AccountState),
    /// The proxy saw a built-in tool execute.
    PolicyViolation(String),
    /// An error ending (or stop reason) the proxy did not classify.
    Unclassified,
}

/// The ACP stop reasons of a turn that ended normally (`Debug` of
/// `StopReason`, as the worker records them). Anything else that is not an
/// error is not proof of success.
const COMPLETED_STOP_REASONS: [&str; 5] = [
    "EndTurn",
    "MaxTokens",
    "MaxTurnRequests",
    "Refusal",
    "Cancelled",
];

/// Classify a turn ending's stop reason. A refusal or violation counts
/// only as the proxy's validated structured result: the error message is
/// exactly the proxy's closed code and its data carries the same code in
/// `cowboy` (`proxy.mjs`). Vendor text that merely contains a code, and
/// every unclassified error, is [`Signal::Unclassified`].
#[must_use]
pub fn classify_stop_reason(stop_reason: &str) -> Signal {
    let Some(error) = stop_reason.strip_prefix("error: ") else {
        return if COMPLETED_STOP_REASONS.contains(&stop_reason) {
            Signal::None
        } else {
            Signal::Unclassified
        };
    };
    proxy_result(error).unwrap_or(Signal::Unclassified)
}

fn closed_code(code: &str) -> Option<&str> {
    (!code.is_empty()
        && code.len() <= 128
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
    .then_some(code)
}

/// The proxy's structured result: `<prefix><code>: <data>`, where `data` is
/// the JSON-RPC error data the ACP error display appends.
fn proxy_result(error: &str) -> Option<Signal> {
    let (message, data) = error.split_once(": ")?;
    let data: serde_json::Value = serde_json::from_str(data).ok()?;
    let cowboy = data.get("cowboy")?.as_object()?;
    let violation = cowboy.get("policy_violation");
    if let Some(tool) = message.strip_prefix(VIOLATION_PREFIX) {
        let tool = closed_code(tool)?;
        return (violation?.as_str()? == tool).then(|| Signal::PolicyViolation(tool.into()));
    }
    if let Some(code) = message.strip_prefix(PROMPT_REJECTED_PREFIX) {
        return prompt_rejection(code, cowboy).then_some(Signal::None);
    }
    let class = closed_code(message.strip_prefix(REFUSAL_PREFIX)?)?;
    if violation.is_some() || cowboy.get("antigravity_backend")?.get("class")?.as_str()? != class {
        return None;
    }
    match AccountState::from_backend_class(class) {
        // The proxy never reports `ok` as an error.
        AccountState::Ok => None,
        state => Some(Signal::Refused(state)),
    }
}

/// Whether a turn ending (`error: …`) or its bare error text is the proxy's
/// complete, consistent prompt rejection: `agy` refused the prompt before its
/// agent loop saw it, so nothing ran and nothing reached the backend. Only
/// such an ending lets the Controller treat the turn as refused input rather
/// than a runtime failure.
#[must_use]
pub fn is_prompt_rejection(ending: &str) -> bool {
    let error = ending.strip_prefix("error: ").unwrap_or(ending);
    let Some((message, data)) = error.split_once(": ") else {
        return false;
    };
    let Some(code) = message.strip_prefix(PROMPT_REJECTED_PREFIX) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(data)
        .ok()
        .and_then(|data| {
            let cowboy = data.get("cowboy")?.as_object()?;
            Some(prompt_rejection(code, cowboy))
        })
        .unwrap_or(false)
}

/// Whether a prompt rejection is the proxy's complete, consistent result: a
/// known code, the same code in `cowboy`, no violation or possible effect,
/// and not-dispatched evidence with zero dispatches, successes, transient
/// retries and refusals.
fn prompt_rejection(code: &str, cowboy: &serde_json::Map<String, serde_json::Value>) -> bool {
    let Some(backend) = cowboy
        .get("antigravity_backend")
        .and_then(|b| b.as_object())
    else {
        return false;
    };
    let count = |key: &str| backend.get(key).and_then(serde_json::Value::as_u64);
    PROMPT_REJECTION_CODES.contains(&code)
        && cowboy.get("policy_violation").is_none()
        && cowboy.get("uncertain_effect").is_none()
        && cowboy.get("prompt_rejected").and_then(|v| v.as_str()) == Some(code)
        && backend.get("class").and_then(|v| v.as_str()) == Some(NOT_DISPATCHED)
        && count("dispatches") == Some(0)
        && count("successes") == Some(0)
        && count("transient") == Some(0)
        && backend
            .get("refusals")
            .and_then(|v| v.as_array())
            .is_some_and(Vec::is_empty)
}

/// Whether a turn ending (`error: …`) or its bare error text is the proxy's
/// complete, consistent non-refusal backend step failure: `agy`'s executor
/// aborted on a backend error (such as HTTP 404 or 400) without an account
/// refusal or policy violation, and the worker stays alive for continuation.
#[must_use]
pub fn is_step_failure(ending: &str) -> bool {
    let error = ending.strip_prefix("error: ").unwrap_or(ending);
    let Some((message, data)) = error.split_once(": ") else {
        return false;
    };
    let Some(code) = message.strip_prefix(STEP_FAILED_PREFIX) else {
        return false;
    };
    if closed_code(code).is_none() {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(data)
        .ok()
        .and_then(|data| {
            let obj = data.as_object()?;
            if obj.get("errorKind").and_then(serde_json::Value::as_str)
                != Some("provider_step_failed")
            {
                return Some(false);
            }
            let cowboy = obj.get("cowboy")?.as_object()?;
            Some(step_failure(cowboy))
        })
        .unwrap_or(false)
}

fn step_failure(cowboy: &serde_json::Map<String, serde_json::Value>) -> bool {
    let Some(backend) = cowboy
        .get("antigravity_backend")
        .and_then(serde_json::Value::as_object)
    else {
        return false;
    };
    let Some(failure) = cowboy
        .get("antigravity_step_failure")
        .and_then(serde_json::Value::as_object)
    else {
        return false;
    };
    let valid_status = match failure.get("status") {
        None | Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::String(status)) => {
            !status.is_empty()
                && status.len() <= 64
                && status.chars().all(|c| c.is_ascii_uppercase() || c == '_')
                && !matches!(
                    status.as_str(),
                    "CANCELLED" | "PERMISSION_DENIED" | "UNAUTHENTICATED"
                )
        }
        Some(_) => false,
    };
    let valid_code = match failure.get("code") {
        None | Some(serde_json::Value::Null) => true,
        Some(value) => value
            .as_u64()
            .is_some_and(|n| (100..=599).contains(&n) && !matches!(n, 401 | 403 | 499)),
    };
    let has_status_or_code = failure.get("status").is_some_and(|v| !v.is_null())
        || failure.get("code").is_some_and(|v| !v.is_null());
    cowboy.get("policy_violation").is_none()
        && cowboy.get("uncertain_effect").is_none()
        && backend.get("class").and_then(serde_json::Value::as_str) == Some("ok")
        && valid_status
        && valid_code
        && has_status_or_code
}

/// The account transition a signal causes: the state to enter (never lower
/// than the current one; the store compares), its reason, and whether the
/// account's units stop. `None` changes nothing.
///
/// Only proven backend refusals (`verification_required`,
/// `location_unsupported`, `rate_limited`, `suspended`) and executed built-in
/// policy violations change account state. Unclassified runtime errors,
/// crashes, and missing evidence fail only the affected turn without parking
/// every session on the account.
#[must_use]
pub fn signal_transition(signal: &Signal) -> Option<Transition> {
    let (state, reason) = match signal {
        Signal::None
        | Signal::Unclassified
        | Signal::Refused(AccountState::Ok | AccountState::UnknownRefusal) => return None,
        Signal::Refused(state) => (*state, state.as_str().to_owned()),
        Signal::PolicyViolation(tool) => (
            AccountState::NeedsAttention,
            format!("policy_violation:{tool}"),
        ),
    };
    Some(Transition {
        state,
        reason,
        stop_units: state.stops_units(),
        until_ms: None,
    })
}

/// An automatic account transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    pub state: AccountState,
    pub reason: String,
    pub stop_units: bool,
    /// The end of a rate limit when the account's usage names it; `None`
    /// holds it [`DEFAULT_RATE_LIMIT_MS`].
    pub until_ms: Option<i64>,
}

/// Owner actions on an account's controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerAction {
    /// Return a non-ok, non-blocked account to `ok` (admits its units again
    /// when they were stopped).
    Clear,
    /// The kill switch: durable `blocked` first, then stop every unit.
    Block,
    /// Lift the kill switch.
    Unblock,
    /// Retry the account's unconfirmed Machine fences.
    StopUnits,
    /// History-preserving native logout of a blocked, stopped account.
    Logout,
}

/// The state an owner action moves the account to, or why it is refused.
pub fn owner_transition(
    action: OwnerAction,
    current: AccountState,
) -> Result<Option<AccountState>, &'static str> {
    match (action, current) {
        (OwnerAction::Block, AccountState::Blocked) => Ok(None),
        (OwnerAction::Block, _) => Ok(Some(AccountState::Blocked)),
        (OwnerAction::Unblock, AccountState::Blocked) => Ok(Some(AccountState::Ok)),
        (OwnerAction::Unblock, _) => Err("account_not_blocked"),
        (OwnerAction::Clear, AccountState::Blocked) => Err("account_blocked_use_unblock"),
        (OwnerAction::Clear, AccountState::Ok) => Ok(None),
        (OwnerAction::Clear, _) => Ok(Some(AccountState::Ok)),
        (OwnerAction::StopUnits, _) | (OwnerAction::Logout, AccountState::Blocked) => Ok(None),
        (OwnerAction::Logout, _) => Err("account_not_blocked"),
    }
}

/// The prefix of every kill-switch logout operation ID.
pub const LOGOUT_OPERATION_PREFIX: &str = "account-logout-";

/// The idempotent operation ID of the kill switch's native logout: one per
/// control revision, so a retry (or a Machine that reconnects later) repeats
/// the same request and the Machine replays its recorded outcome.
#[must_use]
pub fn logout_operation_id(account_id: &str, revision: i64) -> String {
    use sha2::Digest as _;
    let scope = serde_json::to_vec(&("account-logout", account_id, revision))
        .expect("logout scope serializes");
    let digest = sha2::Sha256::digest(scope);
    let mut id = String::from(LOGOUT_OPERATION_PREFIX);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// One Machine's part of an account logout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogoutTargetState {
    /// Not yet answered by the Machine (offline, or the reply was lost).
    Pending,
    /// The native logout ran and the daemon cleared the credential; the
    /// account's history stays in its home.
    SignedOut,
    /// The native logout reported failure.
    Failed,
    /// The Machine could not establish the outcome.
    Unconfirmed,
    /// The owner lifted the kill switch before the Machine was asked.
    Cancelled,
}

/// The account-wide outcome of a logout from its Machine targets.
#[must_use]
pub fn logout_state(targets: &[LogoutTargetState]) -> &'static str {
    use LogoutTargetState as T;
    if targets.is_empty() {
        "not_signed_in"
    } else if targets.contains(&T::Pending) {
        "pending"
    } else if targets.contains(&T::Failed) {
        "failed"
    } else if targets.contains(&T::Unconfirmed) {
        "unconfirmed"
    } else if targets.iter().all(|target| *target == T::SignedOut) {
        "signed_out"
    } else if targets.contains(&T::SignedOut) {
        "partially_signed_out"
    } else {
        "cancelled"
    }
}

/// `YYYY-MM-DD HH:MM UTC` for a parked queue's reason.
#[must_use]
pub fn format_utc(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms).map_or_else(
        || "an unknown time".to_owned(),
        |time| time.format("%Y-%m-%d %H:%M UTC").to_string(),
    )
}

#[cfg(test)]
#[path = "account_controls_tests.rs"]
mod tests;
