//! Versioned fact schemas shared by live capture, projectors and metrics.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::vocabulary::{
    CACHE_KINDS, CACHE_OUTCOMES, DELEGATION_ERROR_CODES, INCIDENT_KINDS, MCP_ERROR_CODES,
    MCP_INNER_OPS, PROMPT_ORIGINS, RESUME_CAUSES, STOP_REASONS, TOOL_KINDS, TOOL_NAMES,
};

#[derive(Debug, Clone, Copy)]
pub enum DimSpec {
    Closed(&'static [&'static str]),
    Bool,
    Int,
    Hex16,
    Token48,
}

impl DimSpec {
    #[must_use]
    pub fn accepts(self, value: &Value) -> bool {
        match self {
            Self::Closed(values) => value.as_str().is_some_and(|s| values.contains(&s)),
            Self::Bool => value.is_boolean(),
            Self::Int => value.as_i64().is_some(),
            Self::Hex16 => value.as_str().is_some_and(|s| is_lower_hex(s, 16)),
            Self::Token48 => value.as_str().is_some_and(is_token48),
        }
    }
}

pub(super) fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(super) fn is_token48(value: &str) -> bool {
    (1..=48).contains(&value.len())
        && value.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

#[derive(Debug)]
pub struct FamilySpec {
    pub schema_version: i32,
    pub dims: &'static [(&'static str, DimSpec)],
    pub measures: &'static [&'static str],
    pub metric_dims: &'static [&'static str],
    pub histogram_measures: &'static [&'static str],
}

use DimSpec::{Bool, Closed, Hex16, Token48};

macro_rules! families {
    ($($variant:ident => $name:literal {
        dims $dims:expr,
        measures $measures:expr,
        metric_dims $metric_dims:expr,
        histograms $histograms:expr $(,)?
    }),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum Family {
            $(#[serde(rename = $name)] $variant),+
        }

        impl Family {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }

            #[must_use]
            pub fn parse(name: &str) -> Option<Self> {
                match name { $($name => Some(Self::$variant),)+ _ => None }
            }

            #[must_use]
            pub const fn spec(self) -> &'static FamilySpec {
                match self {
                    $(Self::$variant => &FamilySpec {
                        schema_version: 1,
                        dims: $dims,
                        measures: $measures,
                        metric_dims: $metric_dims,
                        histogram_measures: $histograms,
                    }),+
                }
            }
        }
    };
}

families! {
    Turn => "turn" {
        dims &[
            ("stop_reason", Closed(STOP_REASONS)),
            ("prompt_origin", Closed(PROMPT_ORIGINS)),
            ("renewed", Bool),
            ("compacted", Bool),
            ("resume_cause", Closed(RESUME_CAUSES)),
        ],
        measures &["input", "uncached_input", "cache_read", "cache_write", "output", "reasoning", "tool_calls", "idle_gap_ms", "duration_ms"],
        metric_dims &["stop_reason", "prompt_origin", "renewed", "compacted", "resume_cause"],
        histograms &["idle_gap_ms", "duration_ms"],
    },
    ToolCall => "tool_call" {
        dims &[
            ("tool_origin", Closed(&["native", "matrix_mcp", "zion_mcp", "other_mcp"])),
            ("tool_kind", Closed(TOOL_KINDS)),
            ("tool_name", Closed(TOOL_NAMES)),
            ("status", Closed(&["completed", "failed", "cancelled", "unknown"])),
            ("retry_of_same_tool", Bool),
        ],
        measures &["duration_ms", "response_bytes"],
        metric_dims &["tool_origin", "tool_kind", "tool_name", "status", "retry_of_same_tool"],
        histograms &["duration_ms", "response_bytes"],
    },
    UserTurn => "user_turn" {
        dims &[
            ("after_cancel", Bool),
            ("length_bucket", Closed(&["0-31", "32-255", "256-2047", "2048+"])),
            ("repeat_of_prior", Bool),
            ("text_key", Hex16),
        ],
        measures &["latency_since_turn_end_ms"],
        metric_dims &["after_cancel", "length_bucket", "repeat_of_prior"],
        histograms &["latency_since_turn_end_ms"],
    },
    McpCall => "mcp_call" {
        dims &[
            ("server", Closed(&["cowboy", "matrix", "zion", "plugin_other", "other"])),
            ("tool_name", Closed(TOOL_NAMES)),
            ("mode", Closed(&["direct", "help", "code", "execute", "receipt", "status", "discovery", "other"])),
            ("inner_op", Closed(MCP_INNER_OPS)),
            ("status", Closed(&["ok", "error", "timeout"])),
            ("error_code", Closed(MCP_ERROR_CODES)),
            ("repeat_help", Bool),
            ("paginated", Bool),
            ("producer_kind", Closed(&["controller_agent_api", "machine_memory_relay", "native_memory_client", "worker_extension_broker"])),
        ],
        measures &["bytes", "duration_ms"],
        metric_dims &["server", "tool_name", "mode", "inner_op", "status", "error_code", "repeat_help", "paginated", "producer_kind"],
        histograms &["bytes", "duration_ms"],
    },
    SkillLoad => "skill_load" {
        dims &[
            ("skill_id", Closed(&["review", "prepare-delegation", "dispatch-plan", "perf", "upgrade", "other"])),
            ("op", Closed(&["list", "get", "read", "config", "load", "prompt"])),
        ],
        measures &["bytes"],
        metric_dims &["skill_id", "op"],
        histograms &["bytes"],
    },
    Delegation => "delegation" {
        dims &[
            ("purpose", Closed(&["delegation", "review", "design_review", "analysis", "image_generate", "image_edit", "other"])),
            ("preset", Token48),
            ("risk", Closed(&["routine", "high", "none", "other"])),
            ("state", Closed(&["queued", "starting", "running", "waiting_input", "stopping", "completed", "failed", "cancelled", "refused", "other"])),
            ("error_code", Closed(DELEGATION_ERROR_CODES)),
            ("verdict", Closed(&["approve", "needs-attention", "incomplete", "other", "none"])),
            ("event", Closed(&["started", "refused", "routed", "preflight", "finished"])),
        ],
        measures &["total_tokens", "uncached_input", "output", "wall_ms", "findings"],
        metric_dims &["purpose", "preset", "risk", "state", "error_code", "verdict", "event"],
        histograms &["wall_ms"],
    },
    ReviewFinding => "review_finding" {
        dims &[
            ("severity", Closed(&["critical", "high", "medium", "low", "other"])),
            ("has_location", Bool),
            ("path_key", Hex16),
        ],
        measures &["line_start", "line_end"],
        metric_dims &["severity", "has_location"],
        histograms &[],
    },
    CacheEvent => "cache_event" {
        dims &[
            ("kind", Closed(CACHE_KINDS)),
            ("outcome", Closed(CACHE_OUTCOMES)),
        ],
        measures &["tokens", "idle_ms"],
        metric_dims &["kind", "outcome"],
        histograms &["idle_ms"],
    },
    ExecutionEvent => "execution_event" {
        dims &[("kind", Closed(INCIDENT_KINDS))],
        measures &["count"],
        metric_dims &["kind"],
        histograms &[],
    },
    Capability => "capability" {
        dims &[
            ("capability", Closed(&["commands", "subagents", "swarm", "workflows", "code_reads", "code_extras", "code_checks"])),
            ("outcome", Closed(&["refused"])),
        ],
        measures &["count"],
        metric_dims &["capability", "outcome"],
        histograms &[],
    },
    PostEdit => "post_edit" {
        dims &[
            ("stage", Closed(&["push", "observation", "followup", "inspect"])),
            ("outcome", Closed(&["nothing_to_deliver", "suppressed", "injected", "not_delivered", "unsupported", "unknown", "delivered", "observed", "resolved", "persisted", "refused", "projected", "other"])),
        ],
        measures &["delay_ms", "diagnostics"],
        metric_dims &["stage", "outcome"],
        histograms &["delay_ms"],
    },
    LlmRequest => "llm_request" {
        dims &[
            ("semantics", Closed(&["inclusive", "exclusive"])),
            ("retention", Closed(&["5m", "1h", "unknown"])),
            ("source", Closed(&["claude_otlp", "deepseek_gateway"])),
        ],
        measures &["input", "uncached_input", "cache_read", "cache_write", "cache_write_5m", "cache_write_1h", "output", "reasoning", "duration_ms", "request_bytes"],
        metric_dims &["semantics", "retention", "source"],
        histograms &["duration_ms", "request_bytes"],
    },
    Cost => "cost" {
        dims &[
            ("grain", Closed(&["turn", "request"])),
            ("price_status", Closed(&["priced", "unknown_model", "unknown_provider"])),
        ],
        measures &["usd_micros"],
        metric_dims &["grain", "price_status"],
        histograms &[],
    },
    AccountWindow => "account_window" {
        dims &[
            ("limit_id", Token48),
            ("window", Closed(&["primary", "secondary"])),
            ("phase", Closed(&["observed", "reset"])),
        ],
        measures &["used_ppm", "expired_unused_ppm"],
        metric_dims &["limit_id", "window", "phase"],
        histograms &[],
    },
    PromptFootprint => "prompt_footprint" {
        dims &[("component", Closed(&["matrix_mcp_tools", "matrix_mcp_instructions", "session_preamble", "renewal_preamble", "memory_relay_recall"]))],
        measures &["bytes"],
        metric_dims &["component"],
        histograms &["bytes"],
    },
    ReleaseMarker => "release_marker" {
        dims &[
            ("component", Closed(&["controller", "machine", "web", "skill", "experiment"])),
            ("change", Closed(&["version", "digest", "transition"])),
        ],
        measures &["count"],
        metric_dims &["component", "change"],
        histograms &[],
    },
    LaneHealth => "lane_health" {
        dims &[
            ("lane", Closed(&["capture", "projector"])),
            ("family", Closed(&["turn", "tool_call", "user_turn", "cache_event", "execution_event", "llm_request", "llm_request.claude_otlp", "llm_request.deepseek_gateway", "cost", "delegation", "review_finding", "account_window", "release_marker"])),
        ],
        measures &["emitted", "dropped", "lag_ms"],
        metric_dims &["lane", "family"],
        histograms &["lag_ms"],
    },
}
