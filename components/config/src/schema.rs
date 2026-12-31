//! Every Service and Device setting, declared once.
//!
//! To add a setting: append a [`Field`] to the right scope, add a typed
//! [`Key`] constant beside it, read it through `Config::get`/`Handle::get`, and
//! regenerate `config/*.example.toml` with `cowboy config init --print`.
//! Decide the scope with docs/configuration.md: a setting lives with the
//! process that enforces it. Keep the fields of one section adjacent.

use std::{borrow::Cow, time::Duration};

use super::{Field, Key, Kind, PatternSyntax, Patterns, Reload, Scope, Value};

// ---- Service (Controller) -------------------------------------------------

pub const TELEMETRY_FRONTEND_PERFORMANCE_PILOT: Key<bool> =
    Key::new(Scope::Service, "telemetry.frontend_performance_pilot");
pub const TELEMETRY_FRONTEND_PERFORMANCE_SCOPE: Key<String> =
    Key::new(Scope::Service, "telemetry.frontend_performance_scope");

pub const SIGNAL_DIGEST_ENABLED: Key<bool> =
    Key::new(Scope::Service, "diagnostics.signal_digest_enabled");
pub const SIGNAL_DIGEST_TRIAGE_SESSION: Key<Vec<String>> =
    Key::new(Scope::Service, "diagnostics.signal_digest_triage_session");
pub const SIGNAL_SOURCE_CATALOG: Key<String> =
    Key::new(Scope::Service, "diagnostics.signal_source_catalog");

/// The status and intake paths read the same live policy. Keep the population
/// closed so a new engine or surface requires its own device acceptance.
pub fn frontend_performance_scope(config: &super::Handle) -> &'static str {
    let config = config.current();
    if !config.get(&TELEMETRY_FRONTEND_PERFORMANCE_PILOT) {
        return "off";
    }
    match config.get(&TELEMETRY_FRONTEND_PERFORMANCE_SCOPE).as_str() {
        "desktop-blink" => "desktop-blink",
        "desktop-webkit" => "desktop-webkit",
        "mobile-webkit" => "mobile-webkit",
        "all" => "all",
        _ => "off",
    }
}

pub const ACCOUNT_REVOCATION_RETRY_INTERVAL: Key<Duration> =
    Key::new(Scope::Service, "accounts.revocation_retry_interval");
pub const ACCOUNT_NATIVE_CLAUDE_LOGIN: Key<bool> =
    Key::new(Scope::Service, "accounts.native_claude_login");
pub const ACCOUNT_NATIVE_CLAUDE_SESSIONS: Key<bool> =
    Key::new(Scope::Service, "accounts.native_claude_sessions");
pub const ACCOUNT_ANTIGRAVITY_ADMITTED: Key<Vec<String>> =
    Key::new(Scope::Service, "accounts.antigravity_admitted");
pub const ACCOUNT_ANTIGRAVITY_ORCHESTRATOR_GRANTS: Key<Vec<String>> =
    Key::new(Scope::Service, "accounts.antigravity_orchestrator_grants");
pub const ACCOUNT_QUOTA_HOLDS: Key<bool> = Key::new(Scope::Service, "accounts.quota_holds");
pub const ACCOUNT_HOLD_AFTER_RESTORE: Key<bool> =
    Key::new(Scope::Service, "accounts.hold_after_restore");
pub const ACCOUNT_MACHINE_BROWSER: Key<bool> = Key::new(Scope::Service, "accounts.machine_browser");
pub const BROWSERS_DEFAULT_MACHINE: Key<String> =
    Key::new(Scope::Service, "browsers.default_machine");
pub const BROWSERS_STANDALONE: Key<bool> = Key::new(Scope::Service, "browsers.standalone");
pub const PROVIDER_ANTIGRAVITY_WRAP_UP_STEERING: Key<bool> =
    Key::new(Scope::Service, "providers.antigravity.wrap_up_steering");
pub const USAGE_PROVIDER_WINDOW: Key<Duration> = Key::new(Scope::Service, "usage.provider_window");
pub const USAGE_REQUESTS_PER_WINDOW: Key<i64> =
    Key::new(Scope::Service, "usage.requests_per_window");
pub const USAGE_ACCOUNT_INTERVAL: Key<Duration> =
    Key::new(Scope::Service, "usage.account_interval");
pub const USAGE_FAILURE_BACKOFF_MAX: Key<Duration> =
    Key::new(Scope::Service, "usage.failure_backoff_max");
pub const DOC_TRANSLATION_MAX_CONCURRENCY: Key<i64> =
    Key::new(Scope::Service, "doc_translation.max_concurrency");
pub const DOC_TRANSLATION_DAILY_TOKEN_BUDGET: Key<i64> =
    Key::new(Scope::Service, "doc_translation.daily_token_budget");
pub const DOC_TRANSLATION_MACHINE_ORDER: Key<Vec<String>> =
    Key::new(Scope::Service, "doc_translation.machine_order");

pub const PLUGIN_GENERATION_RETENTION_INTERVAL: Key<Duration> =
    Key::new(Scope::Service, "plugins.generation_retention_interval");
pub const PLUGIN_DISABLED: Key<Vec<String>> = Key::new(Scope::Service, "plugins.disabled");
pub const PLUGIN_URGENT_RETENTION_COOLDOWN: Key<Duration> =
    Key::new(Scope::Service, "plugins.urgent_retention_cooldown");
pub const PLUGIN_CATALOG_KEEP_RELEASES: Key<i64> =
    Key::new(Scope::Service, "plugins.catalog_keep_releases");
pub const PLUGIN_REPIN_DORMANT_SESSIONS: Key<bool> =
    Key::new(Scope::Service, "plugins.repin_dormant_sessions");
pub const PLUGIN_REPIN_DORMANT_AFTER: Key<Duration> =
    Key::new(Scope::Service, "plugins.repin_dormant_after");
pub const PLUGIN_AUTO_UPDATE_IDLE_SESSIONS: Key<bool> =
    Key::new(Scope::Service, "plugins.auto_update_idle_sessions");
pub const PLUGIN_AUTO_UPDATE_IDLE_AFTER: Key<Duration> =
    Key::new(Scope::Service, "plugins.auto_update_idle_after");
pub const PLUGIN_AUTO_UPDATE_IDLE_LIMIT: Key<Duration> =
    Key::new(Scope::Service, "plugins.auto_update_idle_limit");
pub const NOTIFICATIONS_DELIVERY: Key<bool> = Key::new(Scope::Service, "notifications.delivery");
pub const SESSIONS_RECLAIM_ON_CAPACITY: Key<bool> =
    Key::new(Scope::Service, "sessions.reclaim_on_capacity");
pub const SESSIONS_RECLAIM_MIN_IDLE: Key<Duration> =
    Key::new(Scope::Service, "sessions.reclaim_min_idle");
pub const SESSIONS_MEMORY_RECLAIM: Key<bool> = Key::new(Scope::Service, "sessions.memory_reclaim");
pub const SESSIONS_MEMORY_RECLAIM_BELOW: Key<u64> =
    Key::new(Scope::Service, "sessions.memory_reclaim_below");
pub const SESSIONS_MEMORY_RECLAIM_UNTIL: Key<u64> =
    Key::new(Scope::Service, "sessions.memory_reclaim_until");
pub const SESSIONS_MEMORY_RECLAIM_MIN_IDLE: Key<Duration> =
    Key::new(Scope::Service, "sessions.memory_reclaim_min_idle");
/// The new Service only, like the call limits.
pub const SESSIONS_HIBERNATE_AFTER: Key<Duration> =
    Key::new(Scope::Service, "sessions.hibernate_after");
pub const SESSIONS_CACHE_PRESERVING_OPTIONS: Key<Vec<String>> =
    Key::new(Scope::Service, "sessions.cache_preserving_options");
pub const SESSIONS_CACHE_BREAKING_OPTIONS: Key<Vec<String>> =
    Key::new(Scope::Service, "sessions.cache_breaking_options");
pub const SESSIONS_SUPERVISOR_ENABLED: Key<bool> =
    Key::new(Scope::Service, "sessions.supervisor_enabled");

/// The new Service only: below the reviewed limits of each account.
pub const ACCOUNT_MAX_SESSIONS: Key<i64> =
    Key::new(Scope::Service, "accounts.max_sessions_per_account");
pub const ACCOUNT_MAX_TURNS: Key<i64> = Key::new(Scope::Service, "accounts.max_turns_per_account");
pub const ACCOUNT_MAX_STARTS_PER_HOUR: Key<i64> =
    Key::new(Scope::Service, "accounts.max_starts_per_hour_per_account");
pub const CALLS_MAX_ACTIVE_PER_PARENT: Key<i64> =
    Key::new(Scope::Service, "calls.max_active_per_parent");
pub const CALLS_MAX_CHILDREN_PER_PARENT: Key<i64> =
    Key::new(Scope::Service, "calls.max_children_per_parent");
pub const CALLS_MAX_PER_HOUR_PER_PARENT: Key<i64> =
    Key::new(Scope::Service, "calls.max_per_hour_per_parent");
pub const CALLS_MAX_PER_HOUR: Key<i64> = Key::new(Scope::Service, "calls.max_per_hour");

pub const MEMORY_HOME_MACHINES: Key<Vec<String>> = Key::new(Scope::Service, "memory.home_machines");
pub const PROJECTS_PICKER_HIDDEN: Key<Vec<String>> =
    Key::new(Scope::Service, "projects.picker_hidden");

pub const CAPABILITIES_COMMANDS: Key<Patterns> = Key::new(Scope::Service, "capabilities.commands");
pub const CAPABILITIES_SWARM: Key<Patterns> = Key::new(Scope::Service, "capabilities.swarm");
pub const CAPABILITIES_CODE_READS: Key<Patterns> =
    Key::new(Scope::Service, "capabilities.code_reads");
pub const CAPABILITIES_CODE_EXTRAS: Key<Patterns> =
    Key::new(Scope::Service, "capabilities.code_extras");
pub const CAPABILITIES_POST_EDIT_OBSERVE: Key<Patterns> =
    Key::new(Scope::Service, "capabilities.post_edit_observe");
pub const CAPABILITIES_POST_EDIT_INJECT: Key<Patterns> =
    Key::new(Scope::Service, "capabilities.post_edit_inject");

// Deprecated compatibility keys, live only for existing legacy contexts.
pub const DELEGATION_CODEX_MIN_REMAINING_PERCENT: Key<i64> =
    Key::new(Scope::Service, "delegation.codex_min_remaining_percent");
pub const DELEGATION_SOL_MAX_ACTIVE_PER_PARENT: Key<i64> =
    Key::new(Scope::Service, "delegation.sol_max_active_per_parent");

const ANTIGRAVITY_REMOTE: &[Cow<'static, str>] = &[Cow::Borrowed("antigravity:remote")];

const fn capability_field(key: &Key<Patterns>, default: Patterns, doc: &'static str) -> Field {
    Field {
        key: key.path,
        kind: Kind::Patterns {
            max_items: 32,
            syntax: PatternSyntax::CapabilitySelector,
        },
        default: Value::Patterns(default),
        reload: Reload::Live,
        doc,
    }
}

pub const AUTOMATIONS_ENABLED: Key<bool> = Key::new(Scope::Service, "automations.enabled");
pub const AUTOMATIONS_MIN_INTERVAL: Key<Duration> =
    Key::new(Scope::Service, "automations.min_interval");
pub const AUTOMATIONS_MANUAL_RUN_MIN_INTERVAL: Key<Duration> =
    Key::new(Scope::Service, "automations.manual_run_min_interval");
pub const AUTOMATIONS_MAX_PER_OWNER: Key<i64> =
    Key::new(Scope::Service, "automations.max_automations_per_owner");
pub const AUTOMATIONS_MAX_CONCURRENT_RUNS: Key<i64> =
    Key::new(Scope::Service, "automations.max_concurrent_runs");
pub const AUTOMATIONS_MAX_CONCURRENT_PER_ACCOUNT: Key<i64> =
    Key::new(Scope::Service, "automations.max_concurrent_per_account");
pub const AUTOMATIONS_DEFAULT_TIMEOUT: Key<Duration> =
    Key::new(Scope::Service, "automations.default_timeout");
pub const AUTOMATIONS_MAX_TIMEOUT: Key<Duration> =
    Key::new(Scope::Service, "automations.max_timeout");
pub const AUTOMATIONS_MAX_CONSECUTIVE_FAILURES: Key<i64> =
    Key::new(Scope::Service, "automations.max_consecutive_failures");
pub const AUTOMATIONS_RUN_LEDGER_RETENTION: Key<Duration> =
    Key::new(Scope::Service, "automations.run_ledger_retention");
pub const AUTOMATIONS_MAX_PENDING_REVISIONS: Key<i64> = Key::new(
    Scope::Service,
    "automations.max_pending_revisions_per_automation",
);
pub const AUTOMATIONS_MAX_RETAINED_REVISIONS: Key<i64> = Key::new(
    Scope::Service,
    "automations.max_retained_revisions_per_automation",
);
pub const AUTOMATIONS_MAX_REVISION_STORAGE_BYTES: Key<u64> = Key::new(
    Scope::Service,
    "automations.max_revision_storage_bytes_per_owner",
);
pub const AUTOMATIONS_MAX_ARTIFACT_STORAGE_BYTES: Key<u64> = Key::new(
    Scope::Service,
    "automations.max_artifact_storage_bytes_per_owner",
);

pub const EXPERIMENTS_ENABLED: Key<bool> = Key::new(Scope::Service, "experiments.enabled");
pub const EXPERIMENTS_MAX_ACTIVE: Key<i64> =
    Key::new(Scope::Service, "experiments.max_active_experiments");
pub const EXPERIMENTS_AI_CONTROL_POLICY: Key<String> =
    Key::new(Scope::Service, "experiments.ai_control_policy");
pub const EXPERIMENTS_FACTS_RETENTION_DAYS: Key<i64> =
    Key::new(Scope::Service, "experiments.facts_retention_days");
pub const EXPERIMENTS_HARD_MIN_SESSIONS_PER_ARM: Key<i64> =
    Key::new(Scope::Service, "experiments.hard_min_sessions_per_arm");
pub const EXPERIMENTS_HARD_MIN_DAYS: Key<i64> =
    Key::new(Scope::Service, "experiments.hard_min_days");
pub const EXPERIMENTS_HARD_SRM_ALPHA: Key<String> =
    Key::new(Scope::Service, "experiments.hard_srm_alpha");

pub const EVALS_MODE: Key<String> = Key::new(Scope::Service, "evals.mode");
pub const EVALS_RAW_RETENTION_DAYS: Key<i64> = Key::new(Scope::Service, "evals.raw_retention_days");

pub static SERVICE_FIELDS: &[Field] = &[
    Field {
        key: "memory.home_machines",
        kind: Kind::Identifiers { max_items: 1 },
        default: Value::Patterns(std::borrow::Cow::Borrowed(&[])),
        reload: Reload::Live,
        doc: "The Machine that hosts the memory backend. Sessions on every other Machine\nreach it over their Machine connection, with no network path or credential\nof their own. Empty: those sessions run without memory.",
    },
    Field {
        key: "projects.picker_hidden",
        kind: Kind::Patterns {
            max_items: 64,
            syntax: PatternSyntax::ProjectId,
        },
        default: Value::Patterns(std::borrow::Cow::Borrowed(&[])),
        reload: Reload::Live,
        doc: "Keep matching project IDs out of default project picker lists. Use exact IDs\nor prefixes ending in a single *, for example [\"od-*\"]. Matching is case-sensitive.\nSearch and the picker toggle reveal hidden projects. Sessions and admission are unaffected.",
    },
    capability_field(
        &CAPABILITIES_COMMANDS,
        Cow::Borrowed(ANTIGRAVITY_REMOTE),
        "Antigravity remote sessions that can start Matrix background commands. Other Providers and native sessions cannot enable them.",
    ),
    capability_field(
        &CAPABILITIES_SWARM,
        Cow::Borrowed(&[]),
        "Sessions that can create Swarms or add Swarm workers.",
    ),
    capability_field(
        &CAPABILITIES_CODE_READS,
        Cow::Borrowed(&[]),
        "Sessions that can request Matrix diagnostics, hover and code summaries.",
    ),
    capability_field(
        &CAPABILITIES_CODE_EXTRAS,
        Cow::Borrowed(&[]),
        "Sessions that can request Matrix code search, outlines, symbols and checks.",
    ),
    capability_field(
        &CAPABILITIES_POST_EDIT_OBSERVE,
        Cow::Borrowed(&[]),
        "Sessions that measure post-edit diagnostics in shadow mode.",
    ),
    capability_field(
        &CAPABILITIES_POST_EDIT_INJECT,
        Cow::Borrowed(&[]),
        "Sessions that receive Matrix post-edit diagnostics. Implies observation.",
    ),
    Field {
        key: DELEGATION_CODEX_MIN_REMAINING_PERCENT.path,
        kind: Kind::Integer { min: 0, max: 100 },
        default: Value::Integer(1),
        reload: Reload::Live,
        doc: "Deprecated: only surviving legacy Sol contexts require more than this percent remaining in every account-level Codex usage window. Agents cannot change this Service setting.",
    },
    Field {
        key: DELEGATION_SOL_MAX_ACTIVE_PER_PARENT.path,
        kind: Kind::Integer { min: 1, max: 16 },
        default: Value::Integer(3),
        reload: Reload::Live,
        doc: "Deprecated: maximum active Codex executors per planning session with surviving legacy Sol context. Agents cannot change this Service setting.",
    },
    Field {
        key: "telemetry.frontend_performance_pilot",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Allow the opted-in browser frontend performance pilot.
The Controller stores these histograms locally and never exports them.",
    },
    Field {
        key: "telemetry.frontend_performance_scope",
        kind: Kind::Choice(&["off", "desktop-blink", "desktop-webkit", "mobile-webkit", "all"]),
        default: Value::Choice("off"),
        reload: Reload::Live,
        doc: "Population allowed to collect and send local frontend performance data.
Requires the pilot switch too. All admits desktop Blink and desktop/mobile WebKit (including tablets).",
    },
    Field {
        key: "diagnostics.signal_digest_enabled",
        kind: Kind::Bool,
        default: Value::Bool(true),
        reload: Reload::Live,
        doc: "Run the built-in daily signal digest. No Provider run or Machine activation is needed.",
    },
    Field {
        key: "diagnostics.signal_digest_triage_session",
        kind: Kind::McpServerNames { max_items: 1 },
        default: Value::Patterns(Cow::Borrowed(&[])),
        reload: Reload::Live,
        doc: "Zero or one exact triage Session id. Empty retains unread digests; notices include only that Session owner's UI evidence.",
    },
    Field {
        key: "diagnostics.signal_source_catalog",
        kind: Kind::OptionalAbsolutePath,
        default: Value::Path(Cow::Borrowed("")),
        reload: Reload::Live,
        doc: "Host-owned existing diagnostic sources JSON catalog (source names equal Machine ids). Empty reports remote sources unavailable.",
    },
    Field {
        key: "usage.provider_window",
        kind: Kind::Duration {
            min: Duration::from_mins(2),
            max: Duration::from_hours(1),
        },
        default: Value::Duration(Duration::from_mins(2)),
        reload: Reload::Live,
        doc: "Rolling admission window shared by every account of one usage Provider.\nAll Service quota collectors, manual and automatic, use this durable budget.\nPassive session usage and reads of cached values do not consume it.",
    },
    Field {
        key: "usage.requests_per_window",
        kind: Kind::Integer { min: 1, max: 10 },
        default: Value::Integer(2),
        reload: Reload::Live,
        doc: "Maximum quota collector invocations per Provider window across all accounts.\nStarts are evenly spaced; only one collector per Provider runs at a time.\nNative CLIs own internal HTTP; this is not a model-inference request limit.",
    },
    Field {
        key: "usage.account_interval",
        kind: Kind::Duration {
            min: Duration::from_mins(5),
            max: Duration::from_hours(1),
        },
        default: Value::Duration(Duration::from_mins(5)),
        reload: Reload::Live,
        doc: "Minimum interval between quota queries for the same account, including\nfailures and manual refresh. Changing Machine or login does not reset it.",
    },
    Field {
        key: "usage.failure_backoff_max",
        kind: Kind::Duration {
            min: Duration::from_hours(1),
            max: Duration::from_hours(24),
        },
        default: Value::Duration(Duration::from_hours(1)),
        reload: Reload::Live,
        doc: "Maximum exponential backoff after quota collection failures.\nAuthentication failures wait this long; cached reads remain available.",
    },
    Field {
        key: "accounts.native_claude_sessions",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Allow new named Claude sessions with an admitted native login.\nDoes not start logins or bypass Machine, release, identity or runtime checks.\nDisabling refuses new creation; existing sessions keep their lifecycle checks.",
    },
    Field {
        key: "accounts.native_claude_login",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Allow explicit named Claude native logins on account-aware Machines.\nDoes not enable named session creation, copy credentials, or start a login.\nDisabling refuses new logins; existing receipt recovery and cleanup remain available.",
    },
    Field {
        key: "accounts.antigravity_admitted",
        kind: Kind::Identifiers { max_items: 16 },
        default: Value::Patterns(std::borrow::Cow::Borrowed(&[])),
        reload: Reload::Live,
        doc: "Antigravity account IDs admitted to sign in, create sessions and run turns.\nChecked at login start and completion, session creation, every prompt dispatch\nand every worker revival. Removing an ID parks its queues; nothing is deleted.",
    },
    Field {
        key: "accounts.antigravity_orchestrator_grants",
        kind: Kind::Patterns {
            max_items: 64,
            syntax: PatternSyntax::Glob,
        },
        default: Value::Patterns(std::borrow::Cow::Borrowed(&[])),
        reload: Reload::Live,
        doc: "Explicit `<account_id>@<agy_build>` acceptance grants for Antigravity\nOrchestrator models on Provider releases >= 0.2.54. Without a matching grant\nfor the pinned release's bundled agy build, Orchestrator fails closed.",
    },
    Field {
        key: "accounts.quota_holds",
        kind: Kind::Bool,
        default: Value::Bool(true),
        reload: Reload::Live,
        doc: "Hold each refused quota group of an Antigravity account by itself.\nOff, a second group's refusal parks the whole account until the later reset.\nSwitching either way needs no repair; the account-wide limit is always recorded.",
    },
    Field {
        key: "accounts.hold_after_restore",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Hold every named Claude account when a start finds that the main Store or the\nHome ledger was restored from a backup, or cannot tell. Only the owner's clear\nreleases an account. Switching this off releases nothing.\nSwitching this on holds every named Claude account at once if a file was ever\nrestored before and these holds have not dealt with it, however long ago.\nLook at the Home diagnostics first: `origins` names the last restore of each\nfile. Without a Home, or with PostgreSQL, no restore of the main Store is seen:\nthe accounts are held once, and a later restore holds nothing.",
    },
    Field {
        key: "accounts.antigravity_admission",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Deprecated and ignored: replaced by accounts.antigravity_admitted.\nAccepted so an older configuration still starts; it admits nothing.\nRemove it from the file.",
    },
    Field {
        key: "accounts.machine_browser",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Allow owners to open Machine browsers for accounts they enabled one for.\nRequires the machine_browser Plugin and its host policy on the Machine.\nDisabling refuses new opens and closes viewer streams; snapshots are kept.",
    },
    Field {
        key: "accounts.max_sessions_per_account",
        kind: Kind::Integer { min: 1, max: 1024 },
        default: Value::Integer(1024),
        reload: Reload::Live,
        doc: "New Service only: sessions of one account that hold a worker at the same time.\nThe reviewed limit of an account applies when it is lower. Claude is not affected.",
    },
    Field {
        key: "accounts.max_turns_per_account",
        kind: Kind::Integer { min: 1, max: 1024 },
        default: Value::Integer(1024),
        reload: Reload::Live,
        doc: "New Service only: turns of one account that run at the same time.\nThe reviewed limit of an account applies when it is lower. Claude is not affected.",
    },
    Field {
        key: "accounts.max_starts_per_hour_per_account",
        kind: Kind::Integer { min: 1, max: 1024 },
        default: Value::Integer(1024),
        reload: Reload::Live,
        doc: "New Service only: workers that one account may start in an hour.\nThe reviewed limit of an account applies when it is lower. Claude is not affected.",
    },
    Field {
        key: "accounts.revocation_retry_interval",
        kind: Kind::Duration {
            min: Duration::from_secs(30),
            max: Duration::from_hours(24),
        },
        default: Value::Duration(Duration::from_mins(1)),
        reload: Reload::Live,
        doc: "Delay between bounded recovery pages of existing account revocation intents.\nDoes not start login, probe Providers, or declare upstream logout complete.",
    },
    Field {
        key: "browsers.default_machine",
        kind: Kind::OptionalMachine,
        default: Value::Machine(Cow::Borrowed("")),
        reload: Reload::Live,
        doc: "Preferred Machine for new standalone browsers and unplaced account browsers. Empty leaves the choice to normal placement. Does not override identity restrictions.",
    },
    Field {
        key: "browsers.standalone",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Allow owners to create and open standalone Machine browsers (not tied to any account).\nRequires the machine_browser Plugin and its host policy on the Machine. Pages can reach\nthe Machine's network. Disabling refuses create and open and closes viewer streams;\nhibernate, clear data and delete keep working. Independent of accounts.machine_browser.",
    },
    Field {
        key: "plugins.generation_retention_interval",
        kind: Kind::Duration {
            min: Duration::from_mins(10),
            max: Duration::from_hours(7 * 24),
        },
        default: Value::Duration(Duration::from_hours(6)),
        reload: Reload::Live,
        doc: "How often the Controller asks every connected Device to retire Plugin\ngenerations that no open, hibernated or unpurged session pins.",
    },
    Field {
        key: "plugins.disabled",
        kind: Kind::Identifiers { max_items: 128 },
        default: Value::Patterns(std::borrow::Cow::Borrowed(&[])),
        reload: Reload::Restart,
        doc: "Plugin IDs excluded from the Service Catalog, Provider discovery and host\nactivation. Also blocks new installations and login/session admission.\nUninstall idle Machine installations separately; history and credentials are retained.",
    },
    Field {
        key: "plugins.urgent_retention_cooldown",
        kind: Kind::Duration {
            min: Duration::from_mins(5),
            max: Duration::from_hours(7 * 24),
        },
        default: Value::Duration(Duration::from_hours(1)),
        reload: Reload::Live,
        doc: "Minimum time between extra retention passes for one Device whose\navailable disk is below its declared `disk.low_watermark`.",
    },
    Field {
        key: "plugins.catalog_keep_releases",
        kind: Kind::Integer { min: 0, max: 64 },
        default: Value::Integer(3),
        reload: Reload::Live,
        doc: "Newest releases of each Plugin the Service Catalog keeps beyond the ones a\nrecoverable session pins, a Device reports installed or targets in an install\noperation, or the host policy selects. Each scheduled retention pass retires\nthe other releases once they are a day old, with the artifacts only they used.\n`0` keeps every published release.",
    },
    Field {
        key: "plugins.repin_dormant_sessions",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Move sessions that have been exited without a worker for\n`plugins.repin_dormant_after` to their Device's installed Provider release,\nwhen its native session contract is unchanged, so their old generation can be\nretired. They resume on the new release when opened, like an explicit Reload.",
    },
    Field {
        key: "plugins.repin_dormant_after",
        kind: Kind::Duration {
            min: Duration::from_hours(1),
            max: Duration::from_hours(365 * 24),
        },
        default: Value::Duration(Duration::from_hours(7 * 24)),
        reload: Reload::Live,
        doc: "How long a session must stay dormant before it is re-pinned. Measured\nacross Controller restarts from the first retention pass that saw it dormant.",
    },
    Field {
        key: "plugins.auto_update_idle_sessions",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Move every idle, non-system session to its Device's newer installed\nProvider release once it has had no event for `plugins.auto_update_idle_after`,\nthrough the same gate and native resume as an explicit Reload. A session\nwithout a worker is only re-pinned, so it opens on the new release. Sessions\nthat opted in, or asked to update after their turn, update as soon as idle.",
    },
    Field {
        key: "plugins.auto_update_idle_after",
        kind: Kind::Duration {
            min: Duration::from_mins(5),
            max: Duration::from_hours(7 * 24),
        },
        default: Value::Duration(Duration::from_hours(1)),
        reload: Reload::Live,
        doc: "Idle time before the fleet policy updates a session. Keep it at or above the\nlongest Provider prompt-cache lifetime so the next prompt costs nothing extra.",
    },
    Field {
        key: "plugins.auto_update_idle_limit",
        kind: Kind::Duration {
            min: Duration::from_hours(1),
            max: Duration::from_hours(30 * 24),
        },
        default: Value::Duration(Duration::from_hours(12)),
        reload: Reload::Live,
        doc: "Idle time after which the fleet policy stops restarting a session's worker\nfor each new release. The session then adopts the installed release when it\nis next opened, so one nobody is using does not resume its native session on\nevery release. Workerless sessions are still re-pinned.",
    },
    Field {
        key: "notifications.delivery",
        kind: Kind::Bool,
        default: Value::Bool(true),
        reload: Reload::Live,
        doc: "Deliver task notifications over Web Push. Turning this off stops delivery;\nintents are still recorded and expire unsent. It exists for rollback.",
    },
    Field {
        key: "sessions.reclaim_on_capacity",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "When a new session targets a Device whose session slots are full, hibernate\nthe longest-idle eligible session on it first instead of refusing.\nHibernation sends no model request and the session resumes when opened.",
    },
    Field {
        key: "sessions.reclaim_min_idle",
        kind: Kind::Duration {
            min: Duration::from_mins(5),
            max: Duration::from_hours(7 * 24),
        },
        default: Value::Duration(Duration::from_hours(1)),
        reload: Reload::Live,
        doc: "A session is eligible for reclaim only after this long without any event.\nA Provider prompt cache outlives the process only while unexpired and when\nthe resumed request repeats the same prefix, so below the cache lifetime a\nresume can turn a cache read into a cache write.",
    },
    Field {
        key: "sessions.memory_reclaim",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Hibernate idle sessions on a Device whose reported memory headroom (the\ntightest cgroup limit above its Agent workers, less their usage, plus\ndroppable file cache) falls below memory_reclaim_below, longest-idle first\nand one at a time, until it is back above memory_reclaim_until.",
    },
    Field {
        key: "sessions.memory_reclaim_below",
        kind: Kind::Bytes {
            min: 128 << 20,
            max: 1 << 40,
        },
        default: Value::Bytes(1 << 30),
        reload: Reload::Live,
        doc: "Headroom below which memory reclaim starts.",
    },
    Field {
        key: "sessions.memory_reclaim_until",
        kind: Kind::Bytes {
            min: 128 << 20,
            max: 1 << 40,
        },
        default: Value::Bytes(2 << 30),
        reload: Reload::Live,
        doc: "Headroom at which memory reclaim stops; never below memory_reclaim_below.",
    },
    Field {
        key: "sessions.memory_reclaim_min_idle",
        kind: Kind::Duration {
            min: Duration::from_mins(5),
            max: Duration::from_hours(7 * 24),
        },
        default: Value::Duration(Duration::from_mins(15)),
        reload: Reload::Live,
        doc: "Memory reclaim only hibernates sessions this long without any event. Busy,\npermission-waiting, background-working, system and cache-protected sessions\nare never chosen.",
    },
    Field {
        key: "sessions.hibernate_after",
        kind: Kind::Duration {
            min: Duration::ZERO,
            max: Duration::from_hours(7 * 24),
        },
        default: Value::Duration(Duration::ZERO),
        reload: Reload::Live,
        doc: "New Service only: hibernate every session after this long without work, even\nwhile places are free. 0s hibernates only when another session needs the place.",
    },
    Field {
        key: "sessions.cache_preserving_options",
        kind: Kind::Patterns {
            max_items: 128,
            syntax: PatternSyntax::CacheOptionSelector,
        },
        default: Value::Patterns(std::borrow::Cow::Borrowed(&[])),
        reload: Reload::Live,
        doc: "Live session configuration options known to preserve the Provider prompt\nprefix cache when changed mid-session. Selectors are `<provider>:<option_id>`\nor `<provider>:<option_id>@<model_glob>`, for example\n`[\"claude-code:effort\", \"codex:reasoning_effort\"]` or\n`[\"codex:reasoning_effort@gpt-6*\"]`. Matching options omit the cache-rebuild\nmarker and skip warm-cache confirmation unless overridden by\n`sessions.cache_breaking_options`.",
    },
    Field {
        key: "sessions.cache_breaking_options",
        kind: Kind::Patterns {
            max_items: 128,
            syntax: PatternSyntax::CacheOptionSelector,
        },
        default: Value::Patterns(std::borrow::Cow::Borrowed(&[])),
        reload: Reload::Live,
        doc: "Live session configuration options forced to warn as prompt-cache-breaking\nwhen changed mid-session. Uses the same `<provider>:<option_id>[@<model_glob>]`\nselector syntax as `sessions.cache_preserving_options` and takes precedence\nover both `sessions.cache_preserving_options` and Provider manifest metadata.",
    },
    Field {
        key: "sessions.supervisor_enabled",
        kind: Kind::Bool,
        default: Value::Bool(true),
        reload: Reload::Live,
        doc: "Global switch for optional per-session supervision. Individual sessions\nremain off until explicitly opted in. Setting false disables all session\nsupervisor observation and notifications live.",
    },
    Field {
        key: "providers.antigravity.wrap_up_steering",
        kind: Kind::Bool,
        default: Value::Bool(true),
        reload: Reload::Live,
        doc: "Allow best-effort wrap-up steering hints for verified Antigravity sessions.\nDisabling stops new wrap-up hints live while preserving front-of-queue\nOwner delivery.",
    },
    Field {
        key: "calls.max_active_per_parent",
        kind: Kind::Integer { min: 1, max: 3 },
        default: Value::Integer(3),
        reload: Reload::Live,
        doc: "New Service only: agent calls of one session that run at the same time.\nThe reviewed limit of the release applies when it is lower.",
    },
    Field {
        key: "calls.max_children_per_parent",
        kind: Kind::Integer { min: 1, max: 1024 },
        default: Value::Integer(1024),
        reload: Reload::Live,
        doc: "New Service only: different sessions that one session may call.\nThe reviewed limit of the release applies when it is lower.",
    },
    Field {
        key: "calls.max_per_hour_per_parent",
        kind: Kind::Integer { min: 1, max: 1024 },
        default: Value::Integer(1024),
        reload: Reload::Live,
        doc: "New Service only: agent calls that one session may start in an hour.\nThe reviewed limit of the release applies when it is lower.",
    },
    Field {
        key: "calls.max_per_hour",
        kind: Kind::Integer { min: 1, max: 1024 },
        default: Value::Integer(1024),
        reload: Reload::Live,
        doc: "New Service only: agent calls that all sessions together may start in an hour.\nThe reviewed limit of the release applies when it is lower.",
    },
    Field {
        key: "automations.enabled",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Live,
        doc: "Enable scheduled and manual Matrix Automations dispatch (docs/automations.md).\nDisabling pauses scheduled dispatch immediately while keeping history, pending\napprovals, and active runs intact for clean settlement.",
    },
    Field {
        key: "automations.min_interval",
        kind: Kind::Duration {
            min: Duration::from_mins(1),
            max: Duration::from_hours(24),
        },
        default: Value::Duration(Duration::from_mins(5)),
        reload: Reload::Live,
        doc: "Minimum interval allowed between consecutive scheduled runs of one Automation.",
    },
    Field {
        key: "automations.manual_run_min_interval",
        kind: Kind::Duration {
            min: Duration::from_secs(5),
            max: Duration::from_hours(24),
        },
        default: Value::Duration(Duration::from_mins(1)),
        reload: Reload::Live,
        doc: "Minimum interval between manual `run_now` triggers for the same Automation.",
    },
    Field {
        key: "automations.max_automations_per_owner",
        kind: Kind::Integer { min: 1, max: 512 },
        default: Value::Integer(64),
        reload: Reload::Live,
        doc: "Maximum non-archived Automations owned by one Matrix user.",
    },
    Field {
        key: "automations.max_concurrent_runs",
        kind: Kind::Integer { min: 1, max: 64 },
        default: Value::Integer(4),
        reload: Reload::Live,
        doc: "Maximum concurrent active Automation runs across the entire Controller.",
    },
    Field {
        key: "automations.max_concurrent_per_account",
        kind: Kind::Integer { min: 1, max: 16 },
        default: Value::Integer(2),
        reload: Reload::Live,
        doc: "Maximum concurrent active Automation runs billed to one Provider account.",
    },
    Field {
        key: "automations.default_timeout",
        kind: Kind::Duration {
            min: Duration::from_mins(1),
            max: Duration::from_hours(1),
        },
        default: Value::Duration(Duration::from_mins(15)),
        reload: Reload::Live,
        doc: "Default run timeout when an Automation omits `budget.timeout`.\nClamped at runtime to `automations.max_timeout`.",
    },
    Field {
        key: "automations.max_timeout",
        kind: Kind::Duration {
            min: Duration::from_mins(1),
            max: Duration::from_hours(4),
        },
        default: Value::Duration(Duration::from_hours(1)),
        reload: Reload::Live,
        doc: "Upper bound on per-run timeout declared in `automation.jsonc`.",
    },
    Field {
        key: "automations.max_consecutive_failures",
        kind: Kind::Integer { min: 1, max: 50 },
        default: Value::Integer(5),
        reload: Reload::Live,
        doc: "Consecutive terminal failures before an Automation opens its circuit breaker\nand requires human browser Resume.",
    },
    Field {
        key: "automations.run_ledger_retention",
        kind: Kind::Duration {
            min: Duration::from_hours(7 * 24),
            max: Duration::from_hours(365 * 24),
        },
        default: Value::Duration(Duration::from_hours(90 * 24)),
        reload: Reload::Live,
        doc: "How long terminal Automation run ledger records are retained before GC.",
    },
    Field {
        key: "automations.max_pending_revisions_per_automation",
        kind: Kind::Integer { min: 1, max: 32 },
        default: Value::Integer(5),
        reload: Reload::Live,
        doc: "Maximum unapproved pending revisions retained per Automation before older\npending revisions are rejected or superseded.",
    },
    Field {
        key: "automations.max_retained_revisions_per_automation",
        kind: Kind::Integer { min: 1, max: 128 },
        default: Value::Integer(20),
        reload: Reload::Live,
        doc: "Maximum historical revisions retained per Automation (never pruning active,\npending, or recovery-pinned revisions).",
    },
    Field {
        key: "automations.max_revision_storage_bytes_per_owner",
        kind: Kind::Bytes {
            min: 1 << 20,
            max: 1 << 30,
        },
        default: Value::Bytes(32 << 20),
        reload: Reload::Live,
        doc: "Maximum total stored revision bundle bytes across all Automations for one owner.",
    },
    Field {
        key: "automations.max_artifact_storage_bytes_per_owner",
        kind: Kind::Bytes {
            min: 16 << 20,
            max: 16 << 30,
        },
        default: Value::Bytes(256 << 20),
        reload: Reload::Live,
        doc: "Maximum total Automation run artifact bytes stored for one owner.",
    },
    Field {
        key: "experiments.enabled",
        kind: Kind::Bool,
        default: Value::Bool(true),
        reload: Reload::Live,
        doc: "Enable session-open A/B experiment enrollment on the Controller.\nOperator-only host setting; never editable via configuration.service_set.",
    },
    Field {
        key: "experiments.max_active_experiments",
        kind: Kind::Integer { min: 0, max: 32 },
        default: Value::Integer(8),
        reload: Reload::Live,
        doc: "Maximum concurrent running experiments allowed across all layers for one owner.\nOperator-only host setting; never editable via configuration.service_set.",
    },
    Field {
        key: "experiments.ai_control_policy",
        kind: Kind::Choice(&["read_only", "draft_and_pause"]),
        default: Value::Choice("draft_and_pause"),
        reload: Reload::Live,
        doc: "AI control-plane authority over experiments: read_only permits reads only;\ndraft_and_pause also allows creating/updating drafts, proposing transitions,\ncreating debug sessions, and pausing active experiments. Live activations\nalways require explicit human operator approval.\nOperator-only host setting; never editable via configuration.service_set.",
    },
    Field {
        key: "experiments.facts_retention_days",
        kind: Kind::Integer { min: 1, max: 365 },
        default: Value::Integer(90),
        reload: Reload::Live,
        doc: "Retention window in days for raw deduplicated experiment_mcp_call_facts rows.\nImmutable aggregate decision snapshots are retained independently.\nOperator-only host setting; never editable via configuration.service_set.",
    },
    Field {
        key: "experiments.hard_min_sessions_per_arm",
        kind: Kind::Integer { min: 10, max: 1000 },
        default: Value::Integer(20),
        reload: Reload::Live,
        doc: "Hard lower bound on randomized sessions per arm before decision_rule_insitu_v1\ncan emit go. Experiment specs cannot lower this floor via DB, UI, or MCP.\nOperator-only host setting; never editable via configuration.service_set.",
    },
    Field {
        key: "experiments.hard_min_days",
        kind: Kind::Integer { min: 1, max: 90 },
        default: Value::Integer(3),
        reload: Reload::Live,
        doc: "Hard lower bound on experiment horizon days before decision_rule_insitu_v1\ncan emit go. Experiment specs cannot lower this floor via DB, UI, or MCP.\nOperator-only host setting; never editable via configuration.service_set.",
    },
    Field {
        key: "experiments.hard_srm_alpha",
        kind: Kind::Choice(&["0.0001", "0.0005", "0.001", "0.005", "0.01"]),
        default: Value::Choice("0.001"),
        reload: Reload::Live,
        doc: "Hard sample-ratio-mismatch chi-square alpha threshold for decision_rule_insitu_v1.\nOperator-only host setting; never editable via configuration.service_set.",
    },
    Field {
        key: "evals.mode",
        kind: Kind::Choice(&["off", "monitor", "full"]),
        default: Value::Choice("off"),
        reload: Reload::Restart,
        doc: "Controller Evals capture and projection. Off keeps existing experiment facts only.\nFull currently runs the same lanes as monitor. Operator-only host setting.",
    },
    Field {
        key: "evals.raw_retention_days",
        kind: Kind::Integer { min: 7, max: 365 },
        default: Value::Integer(14),
        reload: Reload::Live,
        doc: "Days that the Controller keeps an Evals fact after it was written and sent to Vela.\nFacts that were not sent are always kept. Operator-only host setting.",
    },
    Field {
        key: "doc_translation.max_concurrency",
        kind: Kind::Integer { min: 1, max: 8 },
        default: Value::Integer(2),
        reload: Reload::Live,
        doc: "Maximum concurrent upstream document translation batches per provider account\nacross all connected tabs and devices.",
    },
    Field {
        key: "doc_translation.daily_token_budget",
        kind: Kind::Integer {
            min: 0,
            max: 50_000_000,
        },
        default: Value::Integer(500_000),
        reload: Reload::Live,
        doc: "Daily UTC token budget for document translation per provider account so\nreading documents cannot exhaust interactive coding quotas. Set 0 to disable\nupstream translation calls while still serving cached blocks.",
    },
    Field {
        key: "doc_translation.machine_order",
        kind: Kind::Identifiers { max_items: 16 },
        default: Value::Patterns(std::borrow::Cow::Borrowed(&[std::borrow::Cow::Borrowed("ovh")])),
        reload: Reload::Live,
        doc: "Machines tried first, in order, for automatic Codex document translation on\nthe owner's named account; other qualifying Machines follow by Machine ID. A\nbatch moves to the next Machine at most once (offline, busy or replica\npending). An owner's pinned Machine ignores this list.",
    },
];

// ---- Device (Machine) -----------------------------------------------------

pub const DEVICE_MAX_SESSIONS: Key<i64> = Key::new(Scope::Device, "capacity.max_sessions");
pub const DEVICE_DRAINING: Key<bool> = Key::new(Scope::Device, "capacity.draining");
pub const DEVICE_DISK_LOW_WATERMARK: Key<u64> = Key::new(Scope::Device, "disk.low_watermark");
pub const DEVICE_CODE_AGENT_RSS: Key<u64> = Key::new(Scope::Device, "code.agent_rss_budget");
pub const DEVICE_CODE_AGENT_PROCESSES: Key<i64> =
    Key::new(Scope::Device, "code.agent_process_budget");
pub const DEVICE_CODE_AGENT_CPU: Key<i64> = Key::new(Scope::Device, "code.agent_cpu_millicores");
pub const DEVICE_ARTIFACT_CACHE_UNREFERENCED_AFTER: Key<Duration> =
    Key::new(Scope::Device, "retention.artifact_cache_unreferenced_after");

pub const DEVICE_CONTROLLER_PROBE_TIMEOUT: Key<Duration> =
    Key::new(Scope::Device, "connection.controller_probe_timeout");

pub const DEVICE_BROWSER_MAX_INSTANCES: Key<i64> = Key::new(Scope::Device, "browser.max_instances");
pub const DEVICE_BROWSER_MEMORY_MAX: Key<u64> = Key::new(Scope::Device, "browser.memory_max");
pub const DEVICE_BROWSER_MEMORY_HIGH: Key<u64> = Key::new(Scope::Device, "browser.memory_high");
pub const DEVICE_BROWSER_MEMORY_RESERVE: Key<u64> =
    Key::new(Scope::Device, "browser.memory_reserve");
pub const DEVICE_BROWSER_MEMORY_INITIAL: Key<u64> =
    Key::new(Scope::Device, "browser.memory_initial");
pub const DEVICE_BROWSER_SESSION_RESERVE: Key<u64> =
    Key::new(Scope::Device, "browser.session_reserve");
pub const DEVICE_BROWSER_CPU_QUOTA: Key<i64> = Key::new(Scope::Device, "browser.cpu_quota_percent");
pub const DEVICE_BROWSER_TASKS_MAX: Key<i64> = Key::new(Scope::Device, "browser.tasks_max");
pub const DEVICE_BROWSER_HIBERNATE_AFTER: Key<Duration> =
    Key::new(Scope::Device, "browser.hibernate_after");
pub const DEVICE_BROWSER_MAX_RUNTIME: Key<Duration> =
    Key::new(Scope::Device, "browser.max_runtime");
pub const DEVICE_BROWSER_PROFILE_MAX_BYTES: Key<u64> =
    Key::new(Scope::Device, "browser.profile_max_bytes");
pub const DEVICE_BROWSER_INSTANCE_MAX_BYTES: Key<u64> =
    Key::new(Scope::Device, "browser.instance_max_bytes");
pub const DEVICE_BROWSER_SNAPSHOT_INTERVAL: Key<Duration> =
    Key::new(Scope::Device, "browser.snapshot_interval");
pub const DEVICE_BROWSER_STAGING_MAX_BYTES: Key<u64> =
    Key::new(Scope::Device, "browser.staging_max_bytes");
pub const DEVICE_BROWSER_MAX_WIDTH: Key<i64> = Key::new(Scope::Device, "browser.max_width");
pub const DEVICE_BROWSER_MAX_HEIGHT: Key<i64> = Key::new(Scope::Device, "browser.max_height");
pub const DEVICE_BROWSER_IPV4_PER_UNIT: Key<bool> =
    Key::new(Scope::Device, "browser.ipv4_per_unit");
pub const DEVICE_BROWSER_IPV4_ONLY: Key<bool> = Key::new(Scope::Device, "browser.ipv4_only");

pub const DEVICE_HEARTBEAT_GAP_SAMPLER: Key<bool> =
    Key::new(Scope::Device, "diagnostics.heartbeat_gap_sampler");
pub const DEVICE_FILE_BUFFERS_ENABLED: Key<bool> = Key::new(Scope::Device, "file_buffers.enabled");
pub const DEVICE_FILE_BUFFERS_MAX_FILE_SIZE: Key<u64> =
    Key::new(Scope::Device, "file_buffers.max_file_size");
pub const DEVICE_FILE_BUFFERS_EXCLUDED: Key<Vec<String>> =
    Key::new(Scope::Device, "file_buffers.excluded");
pub const DEVICE_FILE_BUFFERS_CACHE_MAX_BYTES: Key<u64> =
    Key::new(Scope::Device, "file_buffers.cache_max_bytes");
pub const DEVICE_FILE_BUFFERS_CACHE_MAX_AGE: Key<Duration> =
    Key::new(Scope::Device, "file_buffers.cache_max_age");
pub const DEVICE_FILE_BUFFERS_TARGET_TEMP_MAX_AGE: Key<Duration> =
    Key::new(Scope::Device, "file_buffers.target_temp_max_age");
pub const DEVICE_EXECUTION_USER_MCP: Key<bool> = Key::new(Scope::Device, "execution.user_mcp");
pub const DEVICE_EXECUTION_USER_MCP_ALLOWLIST: Key<Vec<String>> =
    Key::new(Scope::Device, "execution.user_mcp_allowlist");
pub const DEVICE_EXECUTION_MCP_IDLE_STOP: Key<i64> =
    Key::new(Scope::Device, "execution.mcp_idle_stop_sec");
pub const DEVICE_AUTOMATIONS_ENABLED: Key<bool> = Key::new(Scope::Device, "automations.enabled");
pub const DEVICE_AUTOMATIONS_MAX_CONCURRENT_RUNS: Key<i64> =
    Key::new(Scope::Device, "automations.max_concurrent_runs");
pub const DEVICE_AUTOMATIONS_MEMORY_RESERVE: Key<u64> =
    Key::new(Scope::Device, "automations.memory_reserve");
pub const DEVICE_AUTOMATIONS_PREFLIGHT_MEMORY_MAX: Key<u64> =
    Key::new(Scope::Device, "automations.preflight_memory_max");
pub const DEVICE_AUTOMATIONS_PREFLIGHT_CPU_QUOTA: Key<i64> =
    Key::new(Scope::Device, "automations.preflight_cpu_quota_percent");
pub const DEVICE_AUTOMATIONS_PREFLIGHT_TASKS_MAX: Key<i64> =
    Key::new(Scope::Device, "automations.preflight_tasks_max");
pub const DEVICE_AUTOMATIONS_MAX_STORAGE_BYTES: Key<u64> =
    Key::new(Scope::Device, "automations.max_storage_bytes");
pub const DEVICE_AUTOMATIONS_MAX_STORAGE_INODES: Key<i64> =
    Key::new(Scope::Device, "automations.max_storage_inodes");

/// Secrets, binary media and live databases never get a local buffer copy.
const FILE_BUFFERS_EXCLUDED: &[std::borrow::Cow<'static, str>] = &[
    std::borrow::Cow::Borrowed(".env"),
    std::borrow::Cow::Borrowed(".env.*"),
    std::borrow::Cow::Borrowed("*.pem"),
    std::borrow::Cow::Borrowed("*.key"),
    std::borrow::Cow::Borrowed("*.p12"),
    std::borrow::Cow::Borrowed("*.pfx"),
    std::borrow::Cow::Borrowed("*.kdbx"),
    std::borrow::Cow::Borrowed("id_rsa*"),
    std::borrow::Cow::Borrowed("id_ecdsa*"),
    std::borrow::Cow::Borrowed("id_ed25519*"),
    std::borrow::Cow::Borrowed("**/.ssh/**"),
    std::borrow::Cow::Borrowed("**/.gnupg/**"),
    std::borrow::Cow::Borrowed("*.png"),
    std::borrow::Cow::Borrowed("*.jpg"),
    std::borrow::Cow::Borrowed("*.jpeg"),
    std::borrow::Cow::Borrowed("*.gif"),
    std::borrow::Cow::Borrowed("*.webp"),
    std::borrow::Cow::Borrowed("*.pdf"),
    std::borrow::Cow::Borrowed("*.ipynb"),
    std::borrow::Cow::Borrowed("*.db"),
    std::borrow::Cow::Borrowed("*.sqlite"),
    std::borrow::Cow::Borrowed("*.sqlite3"),
];

/// Device byte settings ordered `(lower, upper)`: the effective value (file
/// or default) of `lower` must not exceed that of `upper`.
pub static DEVICE_BYTE_ORDER: &[(&str, &str)] = &[
    ("browser.memory_reserve", "browser.memory_high"),
    ("browser.memory_high", "browser.memory_max"),
];

pub const AUTH_PINNED_CUSTODY_ALLOWED: Key<Vec<String>> =
    Key::new(Scope::Device, "auth.pinned_custody_allowed");

pub static DEVICE_FIELDS: &[Field] = &[
    Field {
        key: "auth.pinned_custody_allowed",
        kind: Kind::Identifiers { max_items: 16 },
        default: Value::Patterns(Cow::Borrowed(&[])),
        reload: Reload::Live,
        doc: "Pinned Providers allowed to store credentials on this Device. Removing a Provider wipes its local credentials.",
    },
    Field {
        key: "code.agent_rss_budget",
        kind: Kind::Bytes {
            min: 0,
            max: 1 << 44,
        },
        default: Value::Bytes(2 << 30),
        reload: Reload::Live,
        doc: "Refuse automatic agent buffer warming when the Machine's Code runtime\nprocess trees reach this aggregate RSS. Shared pages can count more than once.\nThis is an admission threshold, not a kernel memory limit; interactive Code\nrequests remain available. Zero disables automatic warming.",
    },
    Field {
        key: "code.agent_process_budget",
        kind: Kind::Integer { min: 0, max: 4096 },
        default: Value::Integer(32),
        reload: Reload::Live,
        doc: "Refuse automatic agent buffer warming at this aggregate Code process\ncount. Unknown or incomplete ownership also refuses warming; interactive\nrequests remain available. Zero disables automatic warming.",
    },
    Field {
        key: "code.agent_cpu_millicores",
        kind: Kind::Integer {
            min: 0,
            max: 256_000,
        },
        default: Value::Integer(2000),
        reload: Reload::Live,
        doc: "Refuse automatic agent buffer warming when aggregate Code CPU usage over\na fresh 250 ms observation reaches this many millicores (1000 = one core).\nThis is admission control, not a scheduler quota. Zero disables warming.",
    },
    Field {
        key: "connection.controller_probe_timeout",
        kind: Kind::Duration {
            min: Duration::from_secs(5),
            max: Duration::from_mins(10),
        },
        default: Value::Duration(Duration::from_secs(45)),
        reload: Reload::Live,
        doc: "Reconnect when the Controller does not answer a WebSocket Ping within\nthis budget, even if a local proxy still accepts writes. Applies to new probes.",
    },
    Field {
        key: "capacity.max_sessions",
        kind: Kind::Integer { min: 1, max: 1024 },
        default: Value::Integer(8),
        reload: Reload::Restart,
        doc: "Maximum detached ACP sessions this Device accepts.\nAn explicit --max-sessions / MATRIX_MACHINE_MAX_SESSIONS still takes precedence.",
    },
    Field {
        key: "capacity.draining",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Restart,
        doc: "Keep existing sessions alive while refusing new placement.\nAn explicit --draining / MATRIX_MACHINE_DRAINING still takes precedence.",
    },
    Field {
        key: "disk.low_watermark",
        kind: Kind::Bytes {
            min: 0,
            max: 1 << 44,
        },
        default: Value::Bytes(15 << 30),
        reload: Reload::Live,
        doc: "When free space on the filesystem holding the Device state falls below\nthis, the Controller runs an extra retention pass for this Device.\n\"0B\" disables the trigger.",
    },
    Field {
        key: "retention.artifact_cache_unreferenced_after",
        kind: Kind::Duration {
            min: Duration::from_hours(1),
            max: Duration::from_hours(365 * 24),
        },
        default: Value::Duration(Duration::from_hours(7 * 24)),
        reload: Reload::Live,
        doc: "Remove a cached runtime artifact once no retained Plugin generation\nreferences it and it has not been written for this long.",
    },
    Field {
        key: "diagnostics.heartbeat_gap_sampler",
        kind: Kind::Bool,
        default: Value::Bool(true),
        reload: Reload::Live,
        doc: "Attribute worker heartbeat gaps: the Machine broker samples cgroup pressure\nof live workers and their ancestors every 10 s and logs it with each gap.\nfalse stops the sampling and unit queries; gap records stay, without scopes.\nBefore rolling back to a release that does not know it, remove the whole\n[diagnostics] section: older Machines reject it even when empty.",
    },
    Field {
        key: "file_buffers.enabled",
        kind: Kind::Bool,
        default: Value::Bool(true),
        reload: Reload::Live,
        doc: "Remote sessions keep a verified copy of each file they read and edit it\nwith a hash-checked splice on the target instead of resending the file.\nfalse returns every file to whole-file reads and writes.",
    },
    Field {
        key: "file_buffers.max_file_size",
        kind: Kind::Bytes {
            min: 1024,
            max: 4 << 20,
        },
        default: Value::Bytes(2 << 20),
        reload: Reload::Live,
        doc: "Larger files are read and written whole, without a buffered copy.",
    },
    Field {
        key: "file_buffers.excluded",
        kind: Kind::Patterns {
            max_items: 256,
            syntax: PatternSyntax::Glob,
        },
        default: Value::Patterns(std::borrow::Cow::Borrowed(FILE_BUFFERS_EXCLUDED)),
        reload: Reload::Live,
        doc: "Files matching any glob are read and written whole and never copied to\nthis Device. A pattern without `/` matches the file name; one with `/`\nmatches the absolute target path, where `**` spans directories. Matching\nignores ASCII case. Replacing the list drops the defaults.",
    },
    Field {
        key: "file_buffers.cache_max_bytes",
        kind: Kind::Bytes {
            min: 0,
            max: 1 << 30,
        },
        default: Value::Bytes(64 << 20),
        reload: Reload::Live,
        doc: "Each session keeps at most this many bytes of buffered copies, evicting\nthe least recently used first. \"0B\" keeps none.",
    },
    Field {
        key: "file_buffers.cache_max_age",
        kind: Kind::Duration {
            min: Duration::from_mins(1),
            max: Duration::from_hours(30 * 24),
        },
        default: Value::Duration(Duration::from_hours(24)),
        reload: Reload::Live,
        doc: "A buffered copy unused for this long is deleted from this Device.",
    },
    Field {
        key: "file_buffers.target_temp_max_age",
        kind: Kind::Duration {
            min: Duration::from_mins(10),
            max: Duration::from_hours(7 * 24),
        },
        default: Value::Duration(Duration::from_hours(1)),
        reload: Reload::Live,
        doc: "On the target, a temporary or request file an interrupted write left\nbehind is deleted by the next write in its directory once it is this old.",
    },
    // Machine browser instances (docs/machine-browser.md). A changed value
    // applies to the next open; running units keep the properties they were
    // started with.
    Field {
        key: "browser.max_instances",
        kind: Kind::Integer { min: 0, max: 4 },
        default: Value::Integer(1),
        reload: Reload::Live,
        doc: "Machine browser instances that may run at once on this Device. An open\non a full Device first hibernates an instance nobody is viewing. Zero\nrefuses every open while leaving installed snapshots in place.",
    },
    Field {
        key: "browser.memory_max",
        kind: Kind::Bytes {
            min: 1 << 30,
            max: 6 << 30,
        },
        default: Value::Bytes(2 << 30),
        reload: Reload::Live,
        doc: "Upper bound of one browser unit's MemoryMax. An open sets MemoryMax to its\nadmitted budget: this, or less when the Device headroom is short, never\nbelow memory_reserve. It covers every page of the profile, instance, /tmp\nand /dev/shm tmpfs; the kernel OOM-kills inside the unit alone above it.\nNever below memory_high.",
    },
    Field {
        key: "browser.memory_high",
        kind: Kind::Bytes {
            min: 1 << 30,
            max: 6 << 30,
        },
        default: Value::Bytes(1536 << 20),
        reload: Reload::Live,
        doc: "Upper bound of one browser unit's MemoryHigh; the kernel throttles the unit\nabove it. An open uses the lesser of this and its admitted budget less an\neighth (at least 64 MiB). Never below memory_reserve nor above memory_max.",
    },
    Field {
        key: "browser.memory_reserve",
        kind: Kind::Bytes {
            min: 256 << 20,
            max: 6 << 30,
        },
        default: Value::Bytes(768 << 20),
        reload: Reload::Live,
        doc: "Smallest memory budget a browser open is admitted with: about the\nresident working set of Chromium, Xvnc and the window manager. An open is\nrefused when the Device launch ledger cannot reserve at least this beside\nworker starts and the floor. Never above memory_high.",
    },
    Field {
        key: "browser.memory_initial",
        kind: Kind::Bytes {
            min: 0,
            max: 6 << 30,
        },
        default: Value::Bytes(0),
        reload: Reload::Live,
        doc: "Initial budget cap. Zero uses memory_max. Otherwise choose a value\nbetween memory_reserve and memory_max.",
    },
    Field {
        key: "browser.session_reserve",
        kind: Kind::Bytes {
            min: 512 << 20,
            max: 8 << 30,
        },
        default: Value::Bytes(512 << 20),
        reload: Reload::Live,
        doc: "Headroom kept for sessions when admitting or growing a browser.",
    },
    Field {
        key: "browser.cpu_quota_percent",
        kind: Kind::Integer { min: 50, max: 400 },
        default: Value::Integer(200),
        reload: Reload::Live,
        doc: "CPUQuota of one browser unit in percent of one CPU.",
    },
    Field {
        key: "browser.tasks_max",
        kind: Kind::Integer {
            min: 128,
            max: 2048,
        },
        default: Value::Integer(512),
        reload: Reload::Live,
        doc: "TasksMax of one browser unit.",
    },
    Field {
        key: "browser.hibernate_after",
        kind: Kind::Duration {
            min: Duration::from_secs(30),
            max: Duration::from_mins(30),
        },
        default: Value::Duration(Duration::from_secs(120)),
        reload: Reload::Live,
        doc: "A running browser without a live attachment hibernates after this grace:\nits profile is snapshotted and the unit stops.",
    },
    Field {
        key: "browser.max_runtime",
        kind: Kind::Duration {
            min: Duration::from_mins(5),
            max: Duration::from_hours(4),
        },
        default: Value::Duration(Duration::from_mins(30)),
        reload: Reload::Live,
        doc: "Hard cap on one browser run (RuntimeMaxSec of the unit and the Machine's\nown deadline). The Machine stops the browser gracefully, with its snapshot,\n30 s ahead of it.",
    },
    Field {
        key: "browser.profile_max_bytes",
        kind: Kind::Bytes {
            min: 64 << 20,
            max: 1 << 30,
        },
        default: Value::Bytes(256 << 20),
        reload: Reload::Live,
        doc: "Size of the profile tmpfs and of /dev/shm inside one browser instance, and\nthe logical bound of a published profile snapshot.",
    },
    Field {
        key: "browser.instance_max_bytes",
        kind: Kind::Bytes {
            min: 32 << 20,
            max: 512 << 20,
        },
        default: Value::Bytes(128 << 20),
        reload: Reload::Live,
        doc: "Size of the instance tmpfs (HOME, XDG directories, TMPDIR) of one browser.",
    },
    Field {
        key: "browser.snapshot_interval",
        kind: Kind::Duration {
            min: Duration::from_mins(1),
            max: Duration::from_hours(1),
        },
        default: Value::Duration(Duration::from_mins(10)),
        reload: Reload::Live,
        doc: "While a viewer is attached, the browser's profile is snapshotted (frozen,\ncrash-consistent) this often in addition to every graceful stop.",
    },
    Field {
        key: "browser.staging_max_bytes",
        kind: Kind::Bytes {
            min: 256 << 20,
            max: 8 << 30,
        },
        default: Value::Bytes(1 << 30),
        reload: Reload::Live,
        doc: "Device-wide budget for browser snapshot staging in flight. A snapshot that\ndoes not fit under it, or under disk.low_watermark, is refused, never queued.",
    },
    Field {
        key: "browser.max_width",
        kind: Kind::Integer {
            min: 320,
            max: 4096,
        },
        default: Value::Integer(2560),
        reload: Reload::Live,
        doc: "Largest framebuffer width a viewer may request for a browser.",
    },
    Field {
        key: "browser.max_height",
        kind: Kind::Integer {
            min: 480,
            max: 4096,
        },
        default: Value::Integer(1600),
        reload: Reload::Live,
        doc: "Largest framebuffer height a viewer may request for a browser.",
    },
    Field {
        key: "browser.ipv4_only",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Restart,
        doc: "Run all browsers IPv4-only, overriding per-unit selection. At startup\nsnapshot and stop survivors that cannot prove this policy.",
    },
    Field {
        key: "browser.ipv4_per_unit",
        kind: Kind::Bool,
        default: Value::Bool(false),
        reload: Reload::Restart,
        doc: "Advertise IPv4-only support for shared and restricted account browsers\nwhen the sealed IPv4 profile is enforced. Other browsers stay dual-stack.\nRequires a Controller supporting Machine protocol 78. Host owner only.",
    },
    Field {
        key: "execution.user_mcp",
        kind: Kind::Bool,
        default: Value::Bool(true),
        reload: Reload::Live,
        doc: "Allow Antigravity execution keepers on this Device to discover and run\nowner-authored stdio MCP servers from ~/.claude.json. Flipping to false\nblocks new starts and stops running user MCP servers promptly. Host-owner\ndevice.toml only (no AI Matrix MCP write action).",
    },
    Field {
        key: "execution.user_mcp_allowlist",
        kind: Kind::McpServerNames { max_items: 32 },
        default: Value::Patterns(std::borrow::Cow::Borrowed(&[])),
        reload: Reload::Live,
        doc: "Optional allowlist of ~/.claude.json MCP server names permitted on this\nDevice. Empty allows all valid stdio servers; non-empty restricts discovery,\nstart, and running user MCP servers to the listed names. Host-owner\ndevice.toml only (no AI Matrix MCP write action).",
    },
    Field {
        key: "execution.mcp_idle_stop_sec",
        kind: Kind::Integer {
            min: 0,
            max: 86_400,
        },
        default: Value::Integer(900),
        reload: Reload::Live,
        doc: "Stop an opened MCP binding server after this many seconds without a\nrequest. The session's next tool call starts it again. Zero keeps it until\nthe session closes it. Applies to servers opened after the change.",
    },
    Field {
        key: "automations.enabled",
        kind: Kind::Bool,
        default: Value::Bool(true),
        reload: Reload::Live,
        doc: "Allow Matrix Automations to run on this Device (docs/automations.md).\nDisabling refuses new Automation admission while allowing active runs to settle.",
    },
    Field {
        key: "automations.max_concurrent_runs",
        kind: Kind::Integer { min: 0, max: 32 },
        default: Value::Integer(2),
        reload: Reload::Live,
        doc: "Maximum concurrent Automation runs admitted on this Device. Zero refuses\nnew Automation runs.",
    },
    Field {
        key: "automations.memory_reserve",
        kind: Kind::Bytes {
            min: 256 << 20,
            max: 32 << 30,
        },
        default: Value::Bytes(2 << 30),
        reload: Reload::Live,
        doc: "Minimum Device memory headroom reserved beside interactive workers before\nadmitting an Automation run.",
    },
    Field {
        key: "automations.preflight_memory_max",
        kind: Kind::Bytes {
            min: 256 << 20,
            max: 16 << 30,
        },
        default: Value::Bytes(2 << 30),
        reload: Reload::Live,
        doc: "Upper bound MemoryMax for one Automation preflight unit.",
    },
    Field {
        key: "automations.preflight_cpu_quota_percent",
        kind: Kind::Integer { min: 10, max: 400 },
        default: Value::Integer(100),
        reload: Reload::Live,
        doc: "CPUQuota for one Automation preflight unit in percent of one CPU.",
    },
    Field {
        key: "automations.preflight_tasks_max",
        kind: Kind::Integer { min: 32, max: 4096 },
        default: Value::Integer(512),
        reload: Reload::Live,
        doc: "TasksMax for one Automation preflight unit.",
    },
    Field {
        key: "automations.max_storage_bytes",
        kind: Kind::Bytes {
            min: 64 << 20,
            max: 64 << 30,
        },
        default: Value::Bytes(4 << 30),
        reload: Reload::Live,
        doc: "Device-wide byte cap across Automation staged revisions and versioned state.",
    },
    Field {
        key: "automations.max_storage_inodes",
        kind: Kind::Integer {
            min: 1_000,
            max: 10_000_000,
        },
        default: Value::Integer(100_000),
        reload: Reload::Live,
        doc: "Device-wide inode cap across Automation staged revisions and versioned state.",
    },
];

/// Exact MCP server name grammar accepted in `execution.user_mcp_allowlist`.
#[must_use]
pub fn valid_mcp_server_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

pub(super) fn valid_identifier(text: &str) -> bool {
    text.len() <= 128
        && text.split('-').all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}
