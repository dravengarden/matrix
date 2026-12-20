use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionClass {
    Managed,
    /// Launch the accepted binary within its unchanged execution boundary.
    NativePassthrough,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CustodyMode {
    ManagedVault,
    /// Only the native runtime holds credentials and schedules refreshes.
    NativeOwned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeRole {
    Home,
    RuntimeOnly,
    Client,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerRpcKind {
    BrainStream,
    BrainResult,
    BrainBlob,
    HostedSessionMcpForward,
    HomeAdmin,
    Exec,
    Deploy,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PeerRpcRule {
    pub from: NodeRole,
    pub to: NodeRole,
    pub kinds: BTreeSet<PeerRpcKind>,
}

/// Effective policy for the candidate host and selected runtime. The caller
/// resolves the static policy before admission. A fallback is an exact host ID.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostPlacementPolicy {
    pub host_id: String,
    pub role: NodeRole,
    pub deny_vendors: BTreeSet<String>,
    pub pin_runtime_host: Option<String>,
    pub allow_fallback_hosts: BTreeSet<String>,
    pub allow_duplicate_login: bool,
    pub allowed_peer_rpcs: Vec<PeerRpcRule>,
}

/// Supplied by Home after validating the caller's current grant on the active
/// hosted session. Never deserialize a grant from the forwarding peer.
#[derive(Clone, Copy)]
pub struct HomeValidatedGrant<'a> {
    pub caller_id: &'a str,
    pub session_id: &'a str,
    pub scope: &'a str,
}

#[derive(Clone, Copy)]
pub struct McpForward<'a> {
    pub session_id: &'a str,
    pub scope: &'a str,
    pub grant: Option<HomeValidatedGrant<'a>>,
}

#[derive(Clone, Copy)]
pub enum PlacementRequest<'a> {
    /// Canonical vendor ID and binding state for the proposed login.
    Login {
        vendor: &'a str,
        existing_binding: bool,
    },
    /// Inbound RPC on any transport leg. Use the authenticated peer identity
    /// and role, independent of route or request payload.
    PeerRpc {
        peer_id: &'a str,
        peer_role: NodeRole,
        kind: PeerRpcKind,
        forward: Option<McpForward<'a>>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlacementDenial {
    InvalidIdentity,
    VendorDenied,
    HostNotAllowed,
    DuplicateLogin,
    RpcNotAllowed,
    MissingOrMismatchedGrant,
}

pub fn evaluate_placement(
    policy: &HostPlacementPolicy,
    request: PlacementRequest<'_>,
) -> Result<(), PlacementDenial> {
    if !valid_id(&policy.host_id)
        || policy
            .deny_vendors
            .iter()
            .chain(&policy.allow_fallback_hosts)
            .any(|id| !valid_id(id))
    {
        return Err(PlacementDenial::InvalidIdentity);
    }
    match request {
        PlacementRequest::Login {
            vendor,
            existing_binding,
        } => {
            if !valid_id(vendor) {
                return Err(PlacementDenial::InvalidIdentity);
            }
            if policy.deny_vendors.contains(vendor) {
                return Err(PlacementDenial::VendorDenied);
            }
            if let Some(pin) = &policy.pin_runtime_host
                && (!valid_id(pin)
                    || (pin != &policy.host_id
                        && !policy.allow_fallback_hosts.contains(&policy.host_id)))
            {
                return Err(PlacementDenial::HostNotAllowed);
            }
            if existing_binding && !policy.allow_duplicate_login {
                return Err(PlacementDenial::DuplicateLogin);
            }
        }
        PlacementRequest::PeerRpc {
            peer_id,
            peer_role,
            kind,
            forward,
        } => {
            if !valid_id(peer_id) {
                return Err(PlacementDenial::InvalidIdentity);
            }
            if !policy.allows_rpc(peer_role, kind) {
                return Err(PlacementDenial::RpcNotAllowed);
            }
            if kind == PeerRpcKind::HostedSessionMcpForward
                && (policy.role != NodeRole::Home
                    || !forward.is_some_and(|f| f.authorizes(peer_id)))
            {
                return Err(PlacementDenial::MissingOrMismatchedGrant);
            }
        }
    }
    Ok(())
}

impl HostPlacementPolicy {
    fn allows_rpc(&self, from: NodeRole, kind: PeerRpcKind) -> bool {
        // Static rules can narrow the runtime-only boundary in req-4p2k7a.
        let allowed_by_role = match (from, self.role) {
            (NodeRole::RuntimeOnly, NodeRole::Home) => matches!(
                kind,
                PeerRpcKind::BrainStream
                    | PeerRpcKind::BrainResult
                    | PeerRpcKind::BrainBlob
                    | PeerRpcKind::HostedSessionMcpForward
            ),
            (NodeRole::RuntimeOnly, _) | (_, NodeRole::RuntimeOnly) => false,
            _ => true,
        };
        allowed_by_role
            && self
                .allowed_peer_rpcs
                .iter()
                .any(|rule| rule.from == from && rule.to == self.role && rule.kinds.contains(&kind))
    }
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.trim() == value
}

impl McpForward<'_> {
    fn authorizes(self, peer_id: &str) -> bool {
        self.grant.is_some_and(|grant| {
            valid_id(self.session_id)
                && valid_id(self.scope)
                && grant.caller_id == peer_id
                && grant.session_id == self.session_id
                && grant.scope == self.scope
        })
    }
}
