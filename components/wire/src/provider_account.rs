//! Stable credential identities. Display names, email addresses, subscription
//! tiers and authentication generations are deliberately not account identity.

pub use crate::session_agent_key::{SessionAgentKey, is_legacy_agent};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableCredentialBundle {
    pub portable_schema: String,
    pub method_id: String,
    /// Opaque values encoded with standard base64. Bundle keys are declared by
    /// the Provider authentication contract and never appear in logs.
    pub values: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountScope {
    pub backend_id: String,
    pub custody: cowboy_provider_sdk::backend::Custody,
}

#[cfg(any(feature = "full", feature = "machine-host", test))]
pub mod agent_use;
#[cfg(any(feature = "full", feature = "machine-host", test))]
pub mod lineage;
#[cfg(any(feature = "full", feature = "machine-host", test))]
pub mod portable_contract;

/// Whether a native login made under `signed_in` may be used, in place, by the
/// `target` release. The authentication contract fingerprint alone is not
/// enough: it deliberately excludes native identity recipes. Require the whole
/// signed authentication section (methods, identity recipes, credential
/// layout) to be identical as well, so no login, home or credential changes.
#[cfg(any(feature = "full", feature = "machine-host", test))]
pub fn native_release_compatible(
    signed_in: &cowboy_provider_sdk::ProviderManifest,
    target: &cowboy_provider_sdk::ProviderManifest,
) -> bool {
    signed_in.id == target.id
        && signed_in.compatibility.auth_contract_fingerprint
            == target.compatibility.auth_contract_fingerprint
        && serde_json::to_value(&signed_in.authentication).ok()
            == serde_json::to_value(&target.authentication).ok()
}

/// One bounded native authorization response. Validate at every ingress, not
/// just the CLI: embedded newlines would become additional native commands.
#[cfg(any(feature = "full", feature = "machine-host", test))]
pub fn login_code(value: &str) -> Result<&str, &'static str> {
    if value.len() > 4096 {
        return Err("native login code exceeds 4096 bytes");
    }
    let value = value.trim();
    if value.is_empty() || value.contains(['\r', '\n', '\0']) {
        return Err("expected one non-empty native login code");
    }
    Ok(value)
}

/// Native identity reported by a signed Provider after a fresh isolated login.
/// Display labels and credentials are deliberately absent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeIdentity {
    pub authority: String,
    pub subject: String,
    pub tenant: Option<String>,
}

impl NativeIdentity {
    pub fn fingerprint(&self, provider: &str) -> std::result::Result<String, &'static str> {
        let valid = |value: &str| {
            !value.is_empty()
                && value.len() <= 512
                && value.trim() == value
                && !value.chars().any(char::is_control)
        };
        if !valid(&self.authority)
            || !valid(&self.subject)
            || self.tenant.as_deref().is_some_and(|tenant| !valid(tenant))
        {
            return Err("invalid_native_identity");
        }
        // JSON tuple encoding separates fields unambiguously; include a domain
        // and Provider so equal native IDs from different systems cannot alias.
        let bytes = serde_json::to_vec(&(
            "cowboy-native-account-v1",
            provider,
            &self.authority,
            &self.subject,
            &self.tenant,
        ))
        .map_err(|_| "invalid_native_identity")?;
        Ok({
            use sha2::Digest as _;
            sha2::Sha256::digest(&bytes).iter().fold(
                String::with_capacity(64),
                |mut output, byte| {
                    use std::fmt::Write as _;
                    let _ = write!(output, "{byte:02x}");
                    output
                },
            )
        })
    }
}

/// Machine-local native login completion evidence. This is metadata only,
/// never a credential export or authorization to launch a session. Controller
/// admission must additionally bind the authenticated Machine and login claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeProfileReceipt {
    pub account_id: ProviderAccountId,
    pub provider_id: String,
    pub request_id: String,
    pub generation: u64,
    pub method: String,
    pub provider_version: String,
    pub generation_digest: String,
    pub auth_contract_fingerprint: String,
    pub identity: NativeIdentity,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeLoginSpec {
    pub generation: u64,
    pub method: String,
    pub provider_version: String,
    pub generation_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeLogoutRequest {
    pub account_id: ProviderAccountId,
    pub provider_id: String,
    pub generation: u64,
    pub login_request_id: String,
    pub operation_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginStopRequest {
    pub account_id: ProviderAccountId,
    pub provider_id: String,
    pub login_request_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerExitRequest {
    #[serde(
        default,
        skip_serializing_if = "crate::session_agent_key::is_legacy_agent"
    )]
    pub agent_no: Option<u32>,
    pub account_id: ProviderAccountId,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_command_id: Option<String>,
}

#[cfg(any(feature = "full", feature = "machine-host"))]
pub fn account_stop_command_id(
    operation: &str,
    key: &SessionAgentKey,
    account: &ProviderAccountId,
) -> String {
    use sha2::{Digest as _, Sha256};
    let scope = if key.agent_no() == 1 {
        serde_json::to_vec(&(operation, key.session_id(), account))
    } else {
        serde_json::to_vec(&(operation, key.session_id(), account, key.agent_no()))
    }
    .expect("string tuple serializes");
    format!("account-stop-{:x}", Sha256::digest(scope))
}

#[cfg(all(test, any(feature = "full", feature = "machine-host")))]
#[test]
fn account_stop_command_id_keeps_the_legacy_hash_for_agent_one() {
    use crate::session_agent_key::SessionAgentKey;
    use sha2::{Digest as _, Sha256};
    let account = ProviderAccountId::default();
    let legacy = serde_json::to_vec(&("operation", "fixture", &account)).unwrap();
    let first = account_stop_command_id("operation", &SessionAgentKey::new("fixture", 1), &account);
    assert_eq!(first, format!("account-stop-{:x}", Sha256::digest(legacy)));
    assert_ne!(
        first,
        account_stop_command_id("operation", &SessionAgentKey::new("fixture", 2), &account)
    );
}

/// Returned only while a durable account-stop fence covers this launch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerExitObservation {
    pub request: WorkerExitRequest,
    pub launch_id: uuid::Uuid,
}

/// Migration preparation evidence, never permission to launch a worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedBinding {
    pub operation: String,
    pub stopped: WorkerExitObservation,
    pub target: NativeProfileReceipt,
}

/// Historical local cleanup and optional tree evidence, never account revocation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // Preserve independent, versioned historical evidence.
pub struct LoginStopObservation {
    pub request: LoginStopRequest,
    pub process_started: bool,
    pub leader_exited: bool,
    pub candidate_removed: bool,
    #[serde(default)]
    pub process_tree_exited: bool,
}

/// Native command outcome only; not whole-account logout or remote token revocation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeLogoutObservation {
    pub request: NativeLogoutRequest,
    pub succeeded: Option<bool>,
    /// Durable generation tombstone and confirmed removal of its private home.
    #[serde(default)]
    pub profile_cleaned: bool,
    /// Both native trees exited and the native logout outcome is known. Local
    /// crash recovery alone must not manufacture this completion evidence.
    #[serde(default)]
    pub process_trees_exited: bool,
    /// Account sandbox only: the daemon removed the vendor token. Logout
    /// never deletes the account's persistent home.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_cleared: Option<bool>,
    /// Account sandbox only: the account's history stays in its home.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_retained: Option<bool>,
}

/// What an account-sandbox fence command asks of a Machine's daemon
/// (`docs/antigravity-real-accounts-design.md`, "Kill switch and logout").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountFenceAction {
    /// Persist the daemon's account fence, then stop every unit of the
    /// account and confirm none remains (`stop_account`).
    Stop,
    /// Clear the daemon's account fence (`admit_account`); starts nothing.
    Admit,
}

/// One Controller-owned account fence operation for one Machine. The
/// operation ID is derived by the Controller from its durable control state,
/// so a retry after a lost reply repeats exactly the same request; both
/// daemon operations are idempotent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountFenceRequest {
    pub operation_id: String,
    pub provider_id: String,
    pub account_id: ProviderAccountId,
    pub action: AccountFenceAction,
    /// The account control revision that requested this fence. The daemon
    /// orders fence operations by it under the account lock and refuses an
    /// older one (`conflict`), so a delayed admit never undoes a newer stop.
    /// `None` only from a Controller that predates ordering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

/// The daemon's confirmation of an [`AccountFenceRequest`]. A `stop` is only
/// reported after the daemon confirmed no unit of the account remains.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountFenceObservation {
    pub request: AccountFenceRequest,
    /// The daemon's fence epoch after the operation; `None` when the daemon
    /// has never created this account, so no unit of it can exist.
    pub fence_epoch: Option<u64>,
    /// Whether the daemon's account fence is set after the operation.
    pub fenced: bool,
    /// Units the daemon stopped and confirmed gone.
    #[serde(default)]
    pub stopped: Vec<String>,
}

/// What the Controller asks a Machine's account-sandbox daemon
/// (`remove_account`) when a named-only account is revoked: stop every unit
/// of the account, then remove its persistent home and system user.
/// Idempotent per operation ID.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AccountRemoveRequest {
    pub operation_id: String,
    pub provider_id: String,
    pub account_id: ProviderAccountId,
}

/// The daemon's answer to an [`AccountRemoveRequest`]. Only both removals
/// confirmed count; `false` means the daemon could not establish it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AccountRemoveObservation {
    pub request: AccountRemoveRequest,
    /// The account's persistent home no longer exists.
    pub home_removed: bool,
    /// The account's system user no longer exists.
    pub user_removed: bool,
}

/// Controller-authoritative request to purge one native conversation's local
/// artifacts (e.g. Antigravity SQLite DB/WAL/SHM, brain directory, annotations)
/// after verifying zero remaining session/subagent/fork references.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeConversationPurgeRequest {
    pub operation_id: String,
    pub provider_id: String,
    pub account_id: ProviderAccountId,
    pub source_session_id: String,
    pub native_conversation_id: String,
    /// Strictly monotonic Controller claim attempt (>= 1) for `operation_id`.
    /// Machines fence out any queued or delayed dispatch with an older attempt
    /// before unlinking or reporting `Busy`.
    #[serde(default)]
    pub attempt: u64,
}

/// Closed Machine outcome for [`NativeConversationPurgeRequest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeConversationPurgeOutcome {
    /// Confirmed absent on disk (removed or already missing).
    Purged,
    /// A live writer or unconfirmed worker exit still exists; retry later.
    Busy,
    /// Invalid scope/ID, unsupported provider, or path-safety violation.
    Refused,
}

/// Typed Machine receipt answering [`NativeConversationPurgeRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeConversationPurgeObservation {
    pub request: NativeConversationPurgeRequest,
    pub outcome: NativeConversationPurgeOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Prepare one private directory without following a symlink for either the
/// directory or its immediate parent. Call in parent-first order for a scope.
/// Permissions are applied to the opened directory, never to a link target.
/// The service-owned ancestors remain a trusted filesystem boundary; this is
/// not a sandbox against a process with the same UID or root privileges.
#[cfg(any(feature = "full", feature = "machine-host", test))]
pub fn prepare_private_directory(path: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context as _;
    use rustix::fs::{Mode, OFlags, fchmod, mkdirat, open, openat};

    let parent = path.parent().context("Provider directory has no parent")?;
    let name = path.file_name().context("Provider directory has no name")?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = open(parent, flags, Mode::empty())
        .with_context(|| format!("opening Provider directory parent {}", path.display()))?;
    match mkdirat(&parent, name, Mode::RWXU) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => {}
        Err(error) => return Err(error.into()),
    }
    let directory = openat(&parent, name, flags, Mode::empty())
        .with_context(|| format!("opening private Provider directory {}", path.display()))?;
    fchmod(&directory, Mode::RWXU)?;
    Ok(())
}

/// A controller-issued identity, also safe as a single filesystem component.
/// `default` names the existing single-account lineage during migration.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProviderAccountId(String);

/// Providers whose named accounts stay native per Machine: the CLI signs in
/// inside a per-account native home on one Machine, and the credentials
/// never enter a Service vault or reach another Machine. Owner decision
/// (2026-11-17): for safety, Claude named accounts run only on the Machines
/// the host runtime policy admits Claude on (`--provider-runtime-machine`),
/// which native login, session creation, registration and usage enforce.
/// Every other Provider's named accounts keep their credential in the
/// account's Service vault and sign in once for every Machine, including
/// Antigravity by the owner's 2026-12-05 decision.
#[cfg(any(feature = "full", feature = "machine-host", test))]
pub const NATIVE_ONLY_PROVIDERS: &[&str] = &["claude-code"];

/// Additional Providers that refuse a default account without Service admission controls.
pub const NO_DEFAULT_ACCOUNT_PROVIDERS: &[&str] = &["matrix-pi-anthropic"];

/// Terminal reason for a session whose Provider home was destroyed by Device policy.
pub const PROVIDER_CUSTODY_REMOVED: &str = "provider_custody_removed";

/// Machine-side custody requires an explicit Device opt-in for these Providers.
pub const MACHINE_PINNED_CUSTODY_PROVIDERS: &[&str] = &["matrix-pi-anthropic"];

#[cfg(any(feature = "full", feature = "machine-host", test))]
#[must_use]
pub fn no_default_account(provider: &str) -> bool {
    named_only(provider) || NO_DEFAULT_ACCOUNT_PROVIDERS.contains(&provider)
}

/// Providers that have no default account. Every Antigravity credential
/// belongs to its explicitly named, owner-declared account.
#[cfg(any(feature = "full", feature = "machine-host", test))]
pub const NAMED_ONLY_PROVIDERS: &[&str] = &["antigravity"];

/// Whether `provider` refuses the default account entirely.
#[cfg(any(feature = "full", feature = "machine-host", test))]
#[must_use]
pub fn named_only(provider: &str) -> bool {
    NAMED_ONLY_PROVIDERS.contains(&provider)
}

/// Whether `provider`'s named accounts stay native per Machine.
#[cfg(any(feature = "full", feature = "machine-host", test))]
#[must_use]
pub fn native_only(provider: &str) -> bool {
    NATIVE_ONLY_PROVIDERS.contains(&provider)
}

/// Providers whose named accounts support durable account controls
/// (`accounts.control`: `block`, `unblock`, `clear`, `stop_units`, and
/// per-account Machine fences). Decoupled from credential custody
/// (`named_only` / `native_only`): `claude-code` keeps its default account
/// and per-generation native home while opting named accounts into kill-switch
/// and fence controls.
#[cfg(any(feature = "full", feature = "machine-host", test))]
pub const ACCOUNT_CONTROL_PROVIDERS: &[&str] = &["antigravity", "claude-code"];

#[cfg(any(feature = "full", feature = "machine-host", test))]
#[must_use]
pub fn supports_account_controls(provider: &str) -> bool {
    ACCOUNT_CONTROL_PROVIDERS.contains(&provider)
}

/// Whether a Provider requires explicit Service admission
/// (`accounts.antigravity_admitted`) and supports `admit`/`unadmit` and
/// history-preserving kill-switch `logout`.
#[cfg(any(feature = "full", feature = "machine-host", test))]
#[must_use]
pub fn requires_service_admission(provider: &str) -> bool {
    named_only(provider)
}

/// Legacy native credentials never become portable through a default account.
/// A future API-key method requires separate authenticated custody evidence.
#[cfg(any(feature = "full", feature = "machine-host", test))]
pub fn portable_credentials_allowed(
    account: &ProviderAccountId,
    provider: &str,
) -> Result<(), &'static str> {
    if account.is_default() && no_default_account(provider) {
        Err("named_account_required")
    } else if native_only(provider) || provider == "claude-code.anthropic" {
        Err("native_owned_credentials_required")
    } else {
        Ok(())
    }
}

impl Default for ProviderAccountId {
    fn default() -> Self {
        Self("default".into())
    }
}

impl ProviderAccountId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_default(&self) -> bool {
        self.0 == "default"
    }
}

impl TryFrom<String> for ProviderAccountId {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value == "default"
            || (value.len() == 36
                && value.bytes().enumerate().all(|(index, byte)| {
                    if [8, 13, 18, 23].contains(&index) {
                        byte == b'-'
                    } else {
                        byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
                    }
                }))
        {
            Ok(Self(value))
        } else {
            Err("invalid Provider account identity")
        }
    }
}

impl From<ProviderAccountId> for String {
    fn from(value: ProviderAccountId) -> Self {
        value.0
    }
}

impl std::str::FromStr for ProviderAccountId {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versioned_identity_and_native_layout_matrix() {
        use cowboy_provider_sdk::{
            NativeIdentityRecipe, StandardProviderSource,
            backend::{Backend, BackendMethod, CredentialKind, Custody},
            build_package,
        };
        use sha2::{Digest as _, Sha256};
        let source: StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/claude-code/provider.json"))
                .unwrap();
        let signed = build_package(source.compile().unwrap()).unwrap().manifest;
        let method = signed
            .authentication
            .methods
            .iter()
            .find(|m| m.native_identity.is_some())
            .unwrap();
        let recipe = method.native_identity.as_ref().unwrap();
        let NativeIdentityRecipe::FreshLoginJsonV1 { authority, .. } = recipe else {
            panic!()
        };
        let identity = NativeIdentity {
            authority: authority.clone(),
            subject: "user".into(),
            tenant: Some("tenant".into()),
        };
        let legacy = identity.fingerprint_at(1, &signed.id, recipe).unwrap();
        assert_eq!(identity.fingerprint(&signed.id).unwrap(), legacy);
        let schema = &signed.authentication.portable_schema;
        let v2 = identity.fingerprint_at(2, schema, recipe).unwrap();
        assert_ne!(legacy, v2);
        for other in [
            NativeIdentity {
                subject: "other".into(),
                ..identity.clone()
            },
            NativeIdentity {
                tenant: None,
                ..identity.clone()
            },
        ] {
            assert_ne!(other.fingerprint_at(2, schema, recipe).unwrap(), v2);
            assert_ne!(other.fingerprint_at(1, &signed.id, recipe).unwrap(), legacy);
        }
        assert!(
            identity
                .fingerprint_at(
                    2,
                    schema,
                    &NativeIdentityRecipe::OwnerDeclaredV1 {
                        authority: authority.clone()
                    }
                )
                .is_err()
        );
        let mut target = signed.clone();
        let mut unified = method.clone();
        unified.id = "unified".into();
        target.authentication.schema_version = 2;
        target.authentication.methods = vec![unified.clone()];
        target.compatibility.auth_contract_fingerprint = format!(
            "sha256:{:x}",
            Sha256::digest(serde_json::to_vec(&target.authentication).unwrap())
        );
        target.backends = Some(vec![Backend {
            id: "claude-code.anthropic".into(),
            vendor: "anthropic".into(),
            available: true,
            methods: vec![BackendMethod {
                id: unified.id.clone(),
                kind: CredentialKind::Subscription,
                custody: Custody::MachineNative,
                credential_schema: schema.clone(),
                requires_host_placement_pin: true,
                service_admission_required: false,
                network_constraints: vec![],
                identity_extractor: "subject".into(),
            }],
            projection: target.authentication.clone(),
            runtime: target.runtime.clone(),
            presets: vec![],
            model_catalog: Default::default(),
            usage_collector: "usage".into(),
        }]);
        let receipt = &signed.compatibility.auth_contract_fingerprint;
        assert_eq!(
            lineage::native_method(&signed, &target, receipt, &method.id)
                .unwrap()
                .id,
            "unified"
        );
        assert!(lineage::native_method(&signed, &target, "bad", &method.id).is_err());
        let mut sibling = target.clone();
        sibling.backends.as_mut().unwrap()[0].id = "claude-code.deepseek".into();
        assert!(lineage::native_method(&signed, &sibling, receipt, &method.id).is_err());
        target.backends.as_mut().unwrap()[0]
            .projection
            .credential_files
            .clear();
        assert!(lineage::native_method(&signed, &target, receipt, &method.id).is_err());
    }

    #[test]
    fn a_login_follows_only_releases_with_identical_signed_authentication() {
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/claude-code/provider.json"))
                .unwrap();
        let signed_in = source.compile().unwrap();
        let mut next = signed_in.clone();
        next.version = "999.0.0".into();
        next.runtime = signed_in.runtime.clone();
        assert!(native_release_compatible(&signed_in, &next));
        // The fingerprint excludes native identity recipes; any change to the
        // signed authentication section (methods, recipes, layout) refuses.
        let mut recipe = next.clone();
        recipe.authentication.methods.pop();
        assert!(!native_release_compatible(&signed_in, &recipe));
        let mut contract = next.clone();
        contract.compatibility.auth_contract_fingerprint = "sha256:other".into();
        assert!(!native_release_compatible(&signed_in, &contract));
        let mut provider = next;
        provider.id = "claude-deepseek".into();
        assert!(!native_release_compatible(&signed_in, &provider));
    }

    #[test]
    fn authorization_input_is_one_bounded_line() {
        assert_eq!(login_code(" code#state\n"), Ok("code#state"));
        for input in [
            "".into(),
            "secret\ncommand".into(),
            "secret\0".into(),
            "s".repeat(4097),
        ] {
            let error = login_code(&input).unwrap_err();
            assert!(!error.contains("secret"));
        }
    }

    #[test]
    fn native_owned_credentials_are_separate_from_legacy_and_api_accounts() {
        let named = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        assert_eq!(
            portable_credentials_allowed(&named, "claude-code"),
            Err("native_owned_credentials_required")
        );
        assert!(
            portable_credentials_allowed(&ProviderAccountId::default(), "claude-code").is_err()
        );
        // Every other named account keeps its credential in the vault.
        for provider in ["claude-deepseek", "codex", "grok", "antigravity"] {
            assert!(portable_credentials_allowed(&named, provider).is_ok());
        }
        // Antigravity still refuses the default account.
        assert_eq!(
            portable_credentials_allowed(&ProviderAccountId::default(), "antigravity"),
            Err("named_account_required")
        );
        assert!(!named_only("claude-code"));
    }

    #[test]
    fn named_only_providers_sign_the_native_custody_capability() {
        // Readers that predate the named-only fence must refuse the package,
        // so its signed manifest names a capability they cannot parse.
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/antigravity/provider.json"))
                .unwrap();
        let manifest = source.compile().unwrap();
        assert!(named_only(&manifest.id) && !native_only(&manifest.id));
        assert!(
            manifest
                .runtime
                .required_capabilities
                .contains(&cowboy_provider_sdk::RuntimeCapability::ProviderNativeCustodyV1)
        );
        assert_eq!(NAMED_ONLY_PROVIDERS, ["antigravity"]);
        assert!(supports_account_controls("antigravity"));
        assert!(supports_account_controls("claude-code"));
        assert!(!supports_account_controls("codex"));
        assert!(requires_service_admission("antigravity"));
        assert!(!requires_service_admission("claude-code"));
    }

    #[test]
    fn private_scope_rejects_links_without_touching_the_target() {
        use std::fs;
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(target.join("sentinel"), "unchanged").unwrap();
        let alias = root.path().join("alias");
        symlink(&target, &alias).unwrap();
        assert!(prepare_private_directory(&alias).is_err());
        assert!(prepare_private_directory(&alias.join("child")).is_err());
        assert!(!target.join("child").exists());
        assert_eq!(
            fs::read_to_string(target.join("sentinel")).unwrap(),
            "unchanged"
        );
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o755
        );

        let private = root.path().join("private");
        prepare_private_directory(&private).unwrap();
        prepare_private_directory(&private).unwrap();
        assert_eq!(
            fs::metadata(&private).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let file = root.path().join("file");
        fs::write(&file, "unchanged").unwrap();
        assert!(prepare_private_directory(&file).is_err());
        let dangling = root.path().join("dangling");
        symlink(root.path().join("missing"), &dangling).unwrap();
        assert!(prepare_private_directory(&dangling).is_err());
        assert!(!root.path().join("missing").exists());
    }

    #[test]
    fn account_identity_cannot_alias_another_directory() {
        for value in [
            "",
            ".",
            "..",
            "../default",
            "DEFAULT",
            "default/",
            "a\\b",
            "a\0b",
        ] {
            assert!(ProviderAccountId::try_from(value.to_owned()).is_err());
            assert!(serde_json::from_value::<ProviderAccountId>(serde_json::json!(value)).is_err());
        }
        let id = "f21e9462-2cac-4cba-8f11-1a1ed3996ca9";
        assert_eq!(
            ProviderAccountId::try_from(id.to_owned()).unwrap().as_str(),
            id
        );
        assert!(ProviderAccountId::default().is_default());
    }
}
