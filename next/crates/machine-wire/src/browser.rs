//! Machine browser commands and observations, copied from
//! components/wire/src/machine_protocol/machine_browser.rs. The picture and
//! the input travel on a WebSocket of their own, bound by a token for one use,
//! never in these messages.
use crate::{BrowserCapability, BrowserNetwork, ProviderAccountId, Reason};
use serde::{Deserialize, Serialize};

pub const STREAM_PATH: &str = "/api/machine/browser-stream";
pub const STREAM_TOKEN_HEADER: &str = "x-cowboy-browser-stream-token";
/// Largest binary frame relayed in either direction.
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
pub const LEASE_EXPIRY_MS: i64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
    pub scale: u8,
}
impl Viewport {
    #[must_use]
    pub fn valid(&self) -> bool {
        (320..=4096).contains(&self.width)
            && (480..=4096).contains(&self.height)
            && matches!(self.scale, 1 | 2)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Purpose {
    Tab,
}

/// Every command for an instance names the incarnation it expects, so a late
/// one for a replaced instance changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceRef {
    pub account_id: ProviderAccountId,
    pub instance_id: String,
    pub incarnation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyVariant {
    Default,
    Guarded,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Open {
        account_id: ProviderAccountId,
        instance_id: String,
        purpose: Purpose,
        viewport: Viewport,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        network: Option<BrowserNetwork>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        policy_variant: Option<PolicyVariant>,
    },
    Attach {
        instance: InstanceRef,
        attachment_id: String,
        stream_token: String,
        viewport: Viewport,
    },
    Lease {
        instance: InstanceRef,
        attachment_id: String,
        expires_at_ms: i64,
    },
    Detach {
        instance: InstanceRef,
        attachment_id: String,
    },
    Resize {
        instance: InstanceRef,
        attachment_id: String,
        width: u32,
        height: u32,
    },
    Navigate {
        instance: InstanceRef,
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attachment_id: Option<String>,
    },
    Snapshot {
        instance: InstanceRef,
    },
    Hibernate {
        instance: InstanceRef,
    },
    Reset {
        account_id: ProviderAccountId,
        expected_profile_revision: u64,
    },
    Query {
        account_id: ProviderAccountId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Hibernated,
    Starting,
    Detached,
    Attached,
    Stopping,
}
impl State {
    #[must_use]
    pub fn running(self) -> bool {
        matches!(self, Self::Starting | Self::Detached | Self::Attached)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Geometry {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<BrowserNetwork>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_variant: Option<PolicyVariant>,
    /// The command this observation answers, when it answers one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub instance: InstanceRef,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<Geometry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_revision: Option<u64>,
    #[serde(default)]
    pub unsaved_state_lost: bool,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[allow(clippy::large_enum_variant)]
pub enum Event {
    State(StateEvent),
    Capability(BrowserCapability),
    CapabilityLost,
}

/// HTTPS, bounded, no control bytes.
#[must_use]
pub fn valid_url(url: &str) -> bool {
    url.len() <= 2048
        && url.strip_prefix("https://").is_some_and(|r| !r.is_empty())
        && !url
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
}
