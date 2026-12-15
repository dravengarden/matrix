//! Portable Service-vault release carry verification for named accounts.
//!
//! A named account whose credentials live in the Service vault (no native login
//! profile for that generation) carries a session across Provider releases when
//! its verified sealed replica and signed portable contract admit the target
//! release without changing account identity or credential generation.

use super::MachinePluginStore;
use super::worker_exit::WorkerBinding;
use crate::machine_protocol::{PortableCredentialBundle, ProviderAuthAction, SealedProviderAuth};
use crate::provider_account::portable_contract;
use anyhow::{Context, Result, ensure};
use cowboy_provider_sdk::{AuthenticationContract, ProviderPackage, RefreshOwnership};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

const RECONCILED_ENVELOPE_FILE: &str = "reconciled-envelope.json";
const PROJECTED_INPUTS_DIGEST_DOMAIN: &[u8] = b"cowboy-portable-projected-inputs-v1\0";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReconciledEnvelopeMetadata {
    auth_generation: u64,
    auth_contract_fingerprint: String,
    projection_schema: String,
    envelope_signature: String,
}

/// Snapshot of a named account's live Service-vault replica and actual projected
/// runtime launch inputs collected under `auth_candidates` and rechecked right
/// before persisting a replacement worker reservation and releasing its launch
/// gate. Kept strictly in-process (never serialized into schema-1 `WorkerExit`)
/// so the pinned predecessor can still read exit receipts (R3-H3, R3-M18).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableReplicaCarryEvidence {
    pub(super) auth_generation: u64,
    pub(super) auth_contract_fingerprint: String,
    pub(super) projection_schema: String,
    pub(super) method_id: String,
    pub(super) portable_schema: String,
    pub(super) envelope_signature: String,
    pub(super) credential_relative_paths: Vec<String>,
    pub(super) projected_inputs_digest: String,
}

impl PortableReplicaCarryEvidence {
    pub(crate) fn from_projected_runtime(
        envelope: &SealedProviderAuth,
        bundle: &PortableCredentialBundle,
        auth: &AuthenticationContract,
        runtime_dir: &Path,
    ) -> Result<Self> {
        let mut credential_relative_paths: Vec<String> = auth
            .credential_files
            .iter()
            .map(|file| file.relative_path.clone())
            .collect();
        credential_relative_paths.sort();
        credential_relative_paths.dedup();
        let projected_inputs_digest =
            compute_projected_inputs_digest(runtime_dir, &credential_relative_paths)?;
        Ok(Self {
            auth_generation: envelope.auth_generation,
            auth_contract_fingerprint: envelope.auth_contract_fingerprint.clone(),
            projection_schema: envelope.projection_schema.clone(),
            method_id: bundle.method_id.clone(),
            portable_schema: bundle.portable_schema.clone(),
            envelope_signature: envelope.signature.clone(),
            credential_relative_paths,
            projected_inputs_digest,
        })
    }
}

fn compute_projected_inputs_digest(
    runtime_dir: &Path,
    credential_relative_paths: &[String],
) -> Result<String> {
    let mut hasher = Sha256::new();
    hasher.update(PROJECTED_INPUTS_DIGEST_DOMAIN);

    let env_path = runtime_dir.join("environment.json");
    let env_meta = fs::symlink_metadata(&env_path).with_context(|| {
        format!(
            "inspecting Provider auth environment {}",
            env_path.display()
        )
    })?;
    ensure!(
        env_meta.file_type().is_file(),
        "Provider auth environment is not a regular file"
    );
    let env_bytes = fs::read(&env_path)
        .with_context(|| format!("reading Provider auth environment {}", env_path.display()))?;
    ensure!(
        env_bytes.len() <= super::super::MAX_CREDENTIAL_BUNDLE_BYTES,
        "Provider auth environment is too large"
    );
    hasher.update((env_bytes.len() as u64).to_le_bytes());
    hasher.update(&env_bytes);

    let home = runtime_dir.join("home");
    ensure!(home.is_dir(), "Provider auth projection home is missing");
    let mut total = env_bytes.len();
    for relative_path in credential_relative_paths {
        let path = home.join(relative_path);
        super::super::ensure_within(&home, &path)?;
        hasher.update((relative_path.len() as u64).to_le_bytes());
        hasher.update(relative_path.as_bytes());
        match fs::read(&path) {
            Ok(bytes) => {
                ensure!(
                    bytes.len() <= super::super::MAX_CREDENTIAL_VALUE_BYTES,
                    "projected credential value is too large"
                );
                total = total.saturating_add(bytes.len());
                ensure!(
                    total <= super::super::MAX_CREDENTIAL_BUNDLE_BYTES,
                    "projected credential bundle is too large"
                );
                hasher.update([1_u8]);
                hasher.update((bytes.len() as u64).to_le_bytes());
                hasher.update(&bytes);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                hasher.update([0_u8]);
            }
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", path.display()));
            }
        }
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

impl MachinePluginStore {
    /// Retention must also pin the generation of the last *completed*
    /// reconciliation, which can precede replica-current after interruption.
    /// An unreadable marker is not evidence that its projection is disposable.
    pub(in super::super) fn reconciled_auth_generation(
        &self,
        provider_id: &str,
    ) -> Result<Option<u64>> {
        let root = self.auth_provider_root(provider_id).join("runtime");
        let metadata = match super::super::native_identity::read_login_file(
            &root,
            RECONCILED_ENVELOPE_FILE,
            16 * 1024,
        ) {
            Ok(bytes) => serde_json::from_slice::<ReconciledEnvelopeMetadata>(&bytes)?,
            Err(error)
                if error.chain().any(|cause| {
                    cause
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
                }) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        ensure!(
            metadata.auth_generation > 0,
            "invalid reconciled auth generation"
        );
        Ok(Some(metadata.auth_generation))
    }

    pub(in super::super) fn reconciled_envelope_matches(
        &self,
        provider_id: &str,
        envelope: &SealedProviderAuth,
    ) -> bool {
        let path = self
            .auth_provider_root(provider_id)
            .join("runtime")
            .join(RECONCILED_ENVELOPE_FILE);
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        let Ok(meta) = serde_json::from_slice::<ReconciledEnvelopeMetadata>(&bytes) else {
            return false;
        };
        meta.auth_generation == envelope.auth_generation
            && meta.auth_contract_fingerprint == envelope.auth_contract_fingerprint
            && meta.projection_schema == envelope.projection_schema
            && meta.envelope_signature == envelope.signature
    }

    pub(in super::super) fn write_reconciled_envelope(
        &self,
        envelope: &SealedProviderAuth,
    ) -> Result<()> {
        let runtime_root = self
            .auth_provider_root(&envelope.provider_id)
            .join("runtime");
        fs::create_dir_all(&runtime_root)?;
        fs::set_permissions(&runtime_root, fs::Permissions::from_mode(0o700))?;
        let meta = ReconciledEnvelopeMetadata {
            auth_generation: envelope.auth_generation,
            auth_contract_fingerprint: envelope.auth_contract_fingerprint.clone(),
            projection_schema: envelope.projection_schema.clone(),
            envelope_signature: envelope.signature.clone(),
        };
        crate::machine_plugins::atomic_write(
            &runtime_root.join(RECONCILED_ENVELOPE_FILE),
            &serde_json::to_vec(&meta)?,
            0o600,
        )
    }

    pub(in super::super) fn projected_matches_older_materialization(
        &self,
        package: &ProviderPackage,
        current_generation: u64,
        projected: &PortableCredentialBundle,
    ) -> bool {
        let generations = self
            .auth_provider_root(&package.manifest.id)
            .join("materialized/generations");
        let Ok(entries) = fs::read_dir(&generations) else {
            return false;
        };
        for entry in entries.flatten() {
            let Some(generation_num) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u64>().ok())
            else {
                continue;
            };
            if generation_num >= current_generation {
                continue;
            }
            if super::super::projected_credential_bundle(
                &package.manifest.authentication,
                &entry.path(),
                &projected.method_id,
            )
            .is_ok_and(|old| old.materially_equals(projected))
            {
                return true;
            }
        }
        false
    }

    pub(in super::super) fn runtime_requires_reconcile_for_envelope(
        &self,
        package: &ProviderPackage,
        envelope: &SealedProviderAuth,
        bundle: &PortableCredentialBundle,
    ) -> bool {
        if self.reconciled_envelope_matches(&package.manifest.id, envelope) {
            return false;
        }
        if package.manifest.authentication.refresh == RefreshOwnership::Service {
            return true;
        }
        let Ok(Some(canonical)) = self.canonical_runtime_projection(package) else {
            return true;
        };
        let Ok(projected) = super::super::projected_credential_bundle(
            &package.manifest.authentication,
            &canonical,
            &bundle.method_id,
        ) else {
            return true;
        };
        if projected.materially_equals(bundle) {
            return false;
        }
        self.projected_matches_older_materialization(package, envelope.auth_generation, &projected)
    }

    pub(in super::super) fn verify_projected_runtime_for_envelope(
        &self,
        package: &ProviderPackage,
        envelope: &SealedProviderAuth,
        bundle: &PortableCredentialBundle,
        runtime: &Path,
    ) -> Result<()> {
        let auth = &package.manifest.authentication;
        let projected = super::super::projected_credential_bundle(auth, runtime, &bundle.method_id)
            .context("validating Provider runtime credentials")?;
        if auth.refresh == RefreshOwnership::Service {
            ensure!(
                projected.materially_equals(bundle),
                "Provider runtime projection does not match active Service credentials"
            );
        } else if !projected.materially_equals(bundle) {
            ensure!(
                !self.projected_matches_older_materialization(
                    package,
                    envelope.auth_generation,
                    &projected,
                ),
                "Provider runtime projection holds stale credentials from an earlier generation"
            );
        }
        Ok(())
    }

    /// Whether `generation` has an on-disk native profile directory (live,
    /// logged out, or revoked). A native login generation must never carry via
    /// a Service-vault portable replica.
    fn has_native_profile_generation(&self, provider: &str, generation: u64) -> Result<bool> {
        let dir = self
            .native_profile_root(provider)
            .join("generations")
            .join(generation.to_string());
        match fs::symlink_metadata(&dir) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error).context("checking native profile generation directory"),
            Ok(_) => Ok(true),
        }
    }

    fn verify_portable_replica_envelope(
        &self,
        package: &ProviderPackage,
        previous: &WorkerBinding,
        generation: u64,
        retained: &dyn Fn(&str, &str) -> Result<ProviderPackage>,
    ) -> Result<(SealedProviderAuth, PortableCredentialBundle)> {
        let provider_id = &package.manifest.id;
        ensure!(
            !self.account_id.is_default() && generation > 0,
            "named portable session required"
        );
        ensure!(
            !self.native_session(package, generation)
                && !self.has_native_profile_generation(provider_id, generation)?,
            "native login generation cannot carry via portable replica"
        );
        crate::provider_account::portable_credentials_allowed(&self.account_id, provider_id)
            .map_err(anyhow::Error::msg)?;
        let envelope = self
            .latest_auth_envelope(provider_id)?
            .context("session Provider auth replica is missing")?;
        ensure!(
            envelope.auth_generation >= generation,
            "session Provider auth generation is ahead of the Machine replica"
        );
        ensure!(
            envelope.action == ProviderAuthAction::Apply,
            "session Provider auth replica has no credentials"
        );
        let fingerprint = portable_contract::fingerprint(package)?;
        let projection_schema = package.manifest.authentication.projection_schema.clone();
        ensure!(
            envelope.auth_contract_fingerprint == fingerprint
                && envelope.projection_schema == projection_schema,
            "session Provider auth replica uses a different contract"
        );
        let plaintext = self.encryption.open(&envelope)?;
        let bundle: PortableCredentialBundle = serde_json::from_slice(&plaintext)
            .context("decoding Provider runtime credential bundle")?;
        super::super::verify_replica(package, &envelope, &bundle)?;
        if envelope.auth_generation > generation {
            let materialized = self
                .auth_provider_root(provider_id)
                .join("materialized/generations")
                .join(generation.to_string());
            super::super::validate_materialization_metadata(&materialized, package, generation)
                .context("validating historical Provider auth materialization")?;
        }
        if let Ok(prev_pkg) = retained(&previous.provider, &previous.digest) {
            super::super::verify_replica(&prev_pkg, &envelope, &bundle)?;
            ensure!(
                prev_pkg.manifest.id == previous.provider
                    && prev_pkg.manifest.version == previous.version
                    && portable_contract::fingerprint(&prev_pkg)? == fingerprint
                    && prev_pkg.manifest.authentication.projection_schema == projection_schema,
                "previous release portable contract does not match incoming release"
            );
        }
        Ok((envelope, bundle))
    }

    /// Adoption-time check that a named Service-vault session at `generation`
    /// is admissible to carry in place from `previous` to `package`. Does not
    /// require the runtime projection to exist yet (`launch_context` projects
    /// and verifies actual launch inputs before spawn).
    pub(super) fn portable_replica_carry_admitted_with(
        &self,
        package: &ProviderPackage,
        previous: &WorkerBinding,
        generation: u64,
        retained: &dyn Fn(&str, &str) -> Result<ProviderPackage>,
    ) -> Result<()> {
        let _ = self.verify_portable_replica_envelope(package, previous, generation, retained)?;
        Ok(())
    }

    /// Launch-time verification that a named Service-vault session at
    /// `generation` may carry in place from `previous` to `package`, requiring
    /// a completed projection tied to the active sealed envelope and binding to
    /// the actual on-disk runtime launch inputs (R3-H3).
    pub(super) fn portable_replica_carry_evidence_with(
        &self,
        package: &ProviderPackage,
        previous: &WorkerBinding,
        generation: u64,
        retained: &dyn Fn(&str, &str) -> Result<ProviderPackage>,
    ) -> Result<PortableReplicaCarryEvidence> {
        let (envelope, bundle) =
            self.verify_portable_replica_envelope(package, previous, generation, retained)?;
        let provider_id = &package.manifest.id;
        ensure!(
            self.materialization_is_current(package, &envelope)?
                && self.reconciled_envelope_matches(provider_id, &envelope),
            "Provider portable auth projection is incomplete for the active replica"
        );
        let runtime = self
            .auth_provider_root(provider_id)
            .join("runtime/generations")
            .join(generation.to_string());
        super::super::validate_materialization_metadata(&runtime, package, generation)
            .context("validating Provider runtime credential projection")?;
        self.verify_projected_runtime_for_envelope(package, &envelope, &bundle, &runtime)?;
        PortableReplicaCarryEvidence::from_projected_runtime(
            &envelope,
            &bundle,
            &package.manifest.authentication,
            &runtime,
        )
    }

    /// Synchronous local replica and runtime-input evidence rechecked under
    /// `auth_candidates` right before persisting a worker reservation and right
    /// before releasing a systemd launch gate. Avoids hashing retained Provider
    /// packages inline while proving the sealed replica, completed projection
    /// marker, and actual on-disk launch files/environment remain unchanged
    /// (R3-H3).
    pub(super) fn portable_replica_local_carry_evidence_for(
        &self,
        provider_id: &str,
        generation: u64,
        credential_relative_paths: &[String],
    ) -> Result<PortableReplicaCarryEvidence> {
        ensure!(
            !self.account_id.is_default() && generation > 0,
            "named portable session required"
        );
        ensure!(
            !crate::provider_account::native_only(provider_id)
                && !self.has_native_profile_generation(provider_id, generation)?,
            "native login generation cannot carry via portable replica"
        );
        crate::provider_account::portable_credentials_allowed(&self.account_id, provider_id)
            .map_err(anyhow::Error::msg)?;
        let envelope = self
            .latest_auth_envelope(provider_id)?
            .context("session Provider auth replica is missing")?;
        ensure!(
            envelope.auth_generation >= generation,
            "session Provider auth generation is ahead of the Machine replica"
        );
        ensure!(
            envelope.action == ProviderAuthAction::Apply,
            "session Provider auth replica has no credentials"
        );
        let current_materialized = super::super::read_link_name(
            &self
                .auth_provider_root(provider_id)
                .join("materialized/current"),
        );
        ensure!(
            current_materialized.as_deref() == Some(&envelope.auth_generation.to_string())
                && self.reconciled_envelope_matches(provider_id, &envelope),
            "Provider portable auth projection is incomplete for the active replica"
        );
        let plaintext = self.encryption.open(&envelope)?;
        let bundle: PortableCredentialBundle = serde_json::from_slice(&plaintext)
            .context("decoding Provider runtime credential bundle")?;
        if envelope.auth_generation > generation {
            let materialized = self
                .auth_provider_root(provider_id)
                .join("materialized/generations")
                .join(generation.to_string());
            let metadata = super::super::read_materialization_metadata(&materialized)
                .context("validating historical Provider auth materialization")?;
            ensure!(
                metadata.auth_generation == generation
                    && metadata.auth_contract_fingerprint == envelope.auth_contract_fingerprint,
                "Provider runtime projection has conflicting identity"
            );
        }
        let runtime = self
            .auth_provider_root(provider_id)
            .join("runtime/generations")
            .join(generation.to_string());
        let runtime_meta = super::super::read_materialization_metadata(&runtime)
            .context("validating Provider runtime credential projection")?;
        ensure!(
            runtime_meta.auth_generation == generation
                && runtime_meta.auth_contract_fingerprint == envelope.auth_contract_fingerprint,
            "Provider runtime projection has conflicting identity"
        );
        let mut paths = credential_relative_paths.to_vec();
        paths.sort();
        paths.dedup();
        let projected_inputs_digest = compute_projected_inputs_digest(&runtime, &paths)?;
        Ok(PortableReplicaCarryEvidence {
            auth_generation: envelope.auth_generation,
            auth_contract_fingerprint: envelope.auth_contract_fingerprint,
            projection_schema: envelope.projection_schema,
            method_id: bundle.method_id,
            portable_schema: bundle.portable_schema,
            envelope_signature: envelope.signature,
            credential_relative_paths: paths,
            projected_inputs_digest,
        })
    }

    pub(in crate::machine_plugins) fn prepare_launch_auth_home_admitted(
        &self,
        provider_id: &str,
        package: &ProviderPackage,
        generation: u64,
        generation_digest: &str,
        admission: Option<&super::super::native_usage::HostAdmission>,
    ) -> Result<(std::path::PathBuf, Option<PortableReplicaCarryEvidence>)> {
        if self.native_session(package, generation) {
            self.ensure_native_release(package, generation, generation_digest)?;
            return Ok((self.native_profile_home(package, generation)?, None));
        }
        crate::provider_account::portable_credentials_allowed(&self.account_id, provider_id)
            .map_err(anyhow::Error::msg)?;
        let auth = &package.manifest.authentication;
        let envelope = self
            .latest_auth_envelope(provider_id)?
            .context("session Provider auth replica is missing")?;
        ensure!(
            envelope.auth_generation >= generation,
            "session Provider auth generation is ahead of the Machine replica"
        );
        ensure!(
            envelope.action == ProviderAuthAction::Apply,
            "session Provider auth replica has no credentials"
        );
        ensure!(
            envelope.auth_contract_fingerprint == portable_contract::fingerprint(package)?
                && envelope.projection_schema == auth.projection_schema,
            "session Provider auth replica uses a different contract"
        );
        let plaintext = self.encryption.open(&envelope)?;
        let bundle: PortableCredentialBundle = serde_json::from_slice(&plaintext)
            .context("decoding Provider runtime credential bundle")?;
        super::super::verify_replica(package, &envelope, &bundle)?;
        if let Some(admission) = admission {
            admission.remaining()?;
        }
        let materialized = self
            .auth_provider_root(provider_id)
            .join("materialized/generations")
            .join(generation.to_string());
        if envelope.auth_generation == generation {
            // Repair the current immutable materialization before admitting the
            // session when the durable sealed replica is ahead of projections.
            self.materialize_bundle_for_envelope(package, &envelope, &bundle)?;
        } else {
            // Rebuild only this historical runtime directory so `current` never
            // moves backwards for new sessions, after ensuring the active
            // sealed envelope actually finished reconciling canonical runtime
            // projections (R3-H3).
            super::super::validate_materialization_metadata(&materialized, package, generation)
                .context("validating historical Provider auth materialization")?;
            if let Some(admission) = admission {
                admission.remaining()?;
            }
            if !self.materialization_is_current(package, &envelope)?
                || !self.reconciled_envelope_matches(provider_id, &envelope)
            {
                self.materialize_bundle_for_envelope(package, &envelope, &bundle)?;
            }
            self.ensure_runtime_projection(package, generation, &bundle)?;
        }
        ensure!(
            self.materialization_is_current(package, &envelope)?
                && self.reconciled_envelope_matches(provider_id, &envelope),
            "session Provider auth generation is missing projected credentials"
        );
        let runtime = self
            .auth_provider_root(provider_id)
            .join("runtime/generations")
            .join(generation.to_string());
        let migrated_entries = super::super::migrate_legacy_runtime_state(
            auth,
            &materialized.join("home"),
            &runtime.join("home"),
        )
        .context("migrating legacy Provider runtime state")?;
        if migrated_entries > 0 {
            tracing::info!(
                provider = %provider_id,
                auth_generation = generation,
                migrated_entries,
                "migrated legacy Provider state into the writable runtime projection"
            );
        }
        super::super::validate_materialization_metadata(&runtime, package, generation)
            .context("validating Provider runtime credential projection")?;
        self.verify_projected_runtime_for_envelope(package, &envelope, &bundle, &runtime)?;
        let evidence = (!self.account_id.is_default())
            .then(|| {
                PortableReplicaCarryEvidence::from_projected_runtime(
                    &envelope, &bundle, auth, &runtime,
                )
            })
            .transpose()?;
        Ok((runtime.join("home"), evidence))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_protocol::{Platform, SealedProviderAuth};
    use crate::provider_account::ProviderAccountId;
    use base64::Engine as _;
    use chacha20poly1305::{
        Key, XChaCha20Poly1305, XNonce,
        aead::{Aead as _, KeyInit as _, Payload},
    };
    use std::collections::BTreeMap;
    use x25519_dalek::{PublicKey, StaticSecret};

    fn build_deepseek_package(version: &str) -> ProviderPackage {
        let mut source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../../../plugins/matrix-pi-deepseek/provider.json"),
        )
        .unwrap();
        source.version = version.to_owned();
        cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap()
    }

    fn seal_envelope(
        scoped: &MachinePluginStore,
        package: &ProviderPackage,
        signer: &crate::machine_auth::MachineIdentity,
        auth_generation: u64,
        action: ProviderAuthAction,
        bundle: &PortableCredentialBundle,
    ) -> SealedProviderAuth {
        let recipient_bytes = base64::engine::general_purpose::STANDARD
            .decode(scoped.encryption_public_key())
            .unwrap();
        let recipient: [u8; 32] = recipient_bytes.try_into().unwrap();
        let ephemeral = StaticSecret::from([11_u8; 32]);
        let ephemeral_public = PublicKey::from(&ephemeral);
        let shared = ephemeral.diffie_hellman(&PublicKey::from(recipient));
        let key = super::super::super::derive_seal_key(shared.as_bytes());
        let nonce = [13_u8; 24];
        let mut envelope = SealedProviderAuth {
            envelope_schema: 2,
            account_id: scoped.account_id().clone(),
            provider_id: package.manifest.id.clone(),
            auth_generation,
            auth_contract_fingerprint: portable_contract::fingerprint(package).unwrap(),
            projection_schema: package.manifest.authentication.projection_schema.clone(),
            action,
            ephemeral_public_key: base64::engine::general_purpose::STANDARD
                .encode(ephemeral_public.as_bytes()),
            nonce: base64::engine::general_purpose::STANDARD.encode(nonce),
            ciphertext: String::new(),
            service_public_key: signer.public_key().to_owned(),
            signature: String::new(),
        };
        if envelope.action == ProviderAuthAction::Apply {
            let plaintext = serde_json::to_vec(bundle).unwrap();
            let ciphertext = XChaCha20Poly1305::new(Key::from_slice(&key))
                .encrypt(
                    XNonce::from_slice(&nonce),
                    Payload {
                        msg: &plaintext,
                        aad: &super::super::super::provider_auth_aad(&envelope),
                    },
                )
                .unwrap();
            envelope.ciphertext = base64::engine::general_purpose::STANDARD.encode(ciphertext);
        }
        envelope.signature = signer
            .sign_namespaced(
                crate::machine_auth::PROVIDER_AUTH_SIGNATURE_NAMESPACE,
                &envelope.proof(),
            )
            .unwrap();
        envelope
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn portable_service_vault_account_carries_across_compatible_releases_and_rejects_mismatches()
     {
        let temp = tempfile::tempdir().unwrap();
        let store =
            MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".to_owned()).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&temp.path().join("signer"))
                .unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();

        let prev_pkg = build_deepseek_package("3.6.56");
        let next_pkg = build_deepseek_package("3.6.58");
        let mut changed_contract = build_deepseek_package("3.6.59");
        changed_contract.manifest.authentication.projection_schema = "changed-schema-v2".into();

        let bundle = PortableCredentialBundle {
            portable_schema: prev_pkg.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".into(),
            values: BTreeMap::from([(
                "api_key".into(),
                base64::engine::general_purpose::STANDARD.encode("sk-portable"),
            )]),
        };
        let envelope = seal_envelope(
            &scoped,
            &prev_pkg,
            &signer,
            2,
            ProviderAuthAction::Apply,
            &bundle,
        );
        store.apply_auth(&envelope).await.unwrap();
        scoped
            .materialize_bundle_for_envelope(&prev_pkg, &envelope, &bundle)
            .unwrap();
        let cred_paths: Vec<String> = prev_pkg
            .manifest
            .authentication
            .credential_files
            .iter()
            .map(|file| file.relative_path.clone())
            .collect();

        let retained = |_: &str, digest: &str| -> Result<ProviderPackage> {
            match digest {
                "sha256:old" => Ok(prev_pkg.clone()),
                "sha256:new" => Ok(next_pkg.clone()),
                "sha256:changed" => Ok(changed_contract.clone()),
                _ => anyhow::bail!("not installed"),
            }
        };
        let old = WorkerBinding {
            provider: "matrix-pi-deepseek".into(),
            version: "3.6.56".into(),
            digest: "sha256:old".into(),
            generation: 2,
        };
        let next = WorkerBinding {
            provider: "matrix-pi-deepseek".into(),
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
            generation: 2,
        };
        let changed = WorkerBinding {
            provider: "matrix-pi-deepseek".into(),
            version: "3.6.59".into(),
            digest: "sha256:changed".into(),
            generation: 2,
        };

        // Compatible portable release carries cleanly.
        assert!(store.release_carries_with(&account, &old, &next, &retained));
        let local_before = scoped
            .portable_replica_local_carry_evidence_for("matrix-pi-deepseek", 2, &cred_paths)
            .unwrap();
        let full_evidence = scoped
            .portable_replica_carry_evidence_with(&next_pkg, &old, 2, &retained)
            .unwrap();
        assert_eq!(local_before, full_evidence);

        // Changed contract/schema, mismatched auth generation, mismatched version,
        // or missing package MUST be rejected.
        assert!(!store.release_carries_with(&account, &old, &changed, &retained));
        let mut wrong_gen = next.clone();
        wrong_gen.generation = 3;
        assert!(!store.release_carries_with(&account, &old, &wrong_gen, &retained));
        let mut wrong_ver = next.clone();
        wrong_ver.version = "3.6.99".into();
        assert!(!store.release_carries_with(&account, &old, &wrong_ver, &retained));

        // A revoked/on-disk native profile generation directory at generation 2
        // MUST prevent carrying via a portable vault replica.
        let native_gen_dir = scoped
            .native_profile_root("matrix-pi-deepseek")
            .join("generations/2");
        fs::create_dir_all(&native_gen_dir).unwrap();
        assert!(!store.release_carries_with(&account, &old, &next, &retained));
        assert!(
            scoped
                .portable_replica_local_carry_evidence_for("matrix-pi-deepseek", 2, &cred_paths)
                .is_err()
        );
        fs::remove_dir_all(&native_gen_dir).unwrap();
        assert!(store.release_carries_with(&account, &old, &next, &retained));

        // Revoking the portable Service-vault replica rejects both carry and
        // synchronous local recheck under auth_candidates.
        let revoke = seal_envelope(
            &scoped,
            &prev_pkg,
            &signer,
            3,
            ProviderAuthAction::Wipe,
            &bundle,
        );
        store.apply_auth(&revoke).await.unwrap();
        assert!(!store.release_carries_with(&account, &old, &next, &retained));
        assert!(
            scoped
                .portable_replica_local_carry_evidence_for("matrix-pi-deepseek", 2, &cred_paths)
                .is_err()
        );
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn portable_launch_rejects_carry_and_spawn_after_key_rotation() {
        // R2-H4 + R3-M18: if portable credentials rotate after launch_context
        // projected the worker environment, carry verification and final atomic
        // spawn under auth_candidates MUST fail closed before invoking spawn_fn,
        // and the durable WorkerExit receipt MUST omit portable_carry to stay
        // readable by the schema-1 predecessor.
        let temp = tempfile::tempdir().unwrap();
        let store =
            MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".to_owned()).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&temp.path().join("signer"))
                .unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();

        let prev_pkg = build_deepseek_package("3.6.56");
        let next_pkg = build_deepseek_package("3.6.58");

        let bundle_1 = PortableCredentialBundle {
            portable_schema: prev_pkg.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".into(),
            values: BTreeMap::from([(
                "api_key".into(),
                base64::engine::general_purpose::STANDARD.encode("sk-key-1"),
            )]),
        };
        let env_1 = seal_envelope(
            &scoped,
            &prev_pkg,
            &signer,
            2,
            ProviderAuthAction::Apply,
            &bundle_1,
        );
        store.apply_auth(&env_1).await.unwrap();
        let (_, launch_ev_1) = scoped
            .prepare_launch_auth_home_admitted(
                "matrix-pi-deepseek",
                &prev_pkg,
                2,
                "sha256:old",
                None,
            )
            .unwrap();
        let launch_ev_1 = launch_ev_1.expect("named portable evidence");

        // Rotate credentials to sk-key-2 at generation 2 (new sealed envelope
        // signature while session auth_generation remains 2).
        let bundle_2 = PortableCredentialBundle {
            portable_schema: prev_pkg.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".into(),
            values: BTreeMap::from([(
                "api_key".into(),
                base64::engine::general_purpose::STANDARD.encode("sk-key-2"),
            )]),
        };
        let env_2 = seal_envelope(
            &scoped,
            &next_pkg,
            &signer,
            2,
            ProviderAuthAction::Apply,
            &bundle_2,
        );
        assert_ne!(env_1.signature, env_2.signature);
        store.apply_auth(&env_2).await.unwrap();
        let (_, launch_ev_2) = scoped
            .prepare_launch_auth_home_admitted(
                "matrix-pi-deepseek",
                &next_pkg,
                2,
                "sha256:new",
                None,
            )
            .unwrap();
        let launch_ev_2 = launch_ev_2.expect("named portable evidence");

        let launch: crate::runtime_wire::StartSession = serde_json::from_value(serde_json::json!({
            "session_id": "sess-r2-h4",
            "provider": "matrix-pi-deepseek",
            "provider_account_id": account.as_str(),
            "provider_version": "3.6.58",
            "provider_generation_digest": "sha256:new",
            "provider_auth_generation": 2,
            "cwd": "/tmp",
            "generation": "worker"
        }))
        .unwrap();

        // Stale launch evidence (from env_1 before rotation) MUST fail closed
        // inside begin_and_spawn_contained_account_worker BEFORE spawn_fn runs.
        let mut spawn_called = false;
        let err = store
            .begin_and_spawn_contained_account_worker(
                &launch,
                None,
                None,
                Some(&launch_ev_1),
                None,
                |_| {
                    spawn_called = true;
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(
            !spawn_called,
            "spawn_fn must never run on stale credentials"
        );
        assert!(
            err.to_string().contains("credentials changed"),
            "unexpected error: {err:#}"
        );

        // Matching launch evidence (env_2) succeeds, keeps portable evidence
        // strictly in process (R3-M18), and writes a predecessor-readable
        // schema-1 WorkerExit receipt with no `portable_carry` field.
        let ((), launch_id) = store
            .begin_and_spawn_contained_account_worker(
                &launch,
                None,
                None,
                Some(&launch_ev_2),
                None,
                |_| {
                    spawn_called = true;
                    Ok(())
                },
            )
            .unwrap();
        assert!(spawn_called);
        let receipt = store
            .account_worker_exit_current("sess-r2-h4")
            .unwrap()
            .unwrap();
        assert_eq!(receipt.launch, launch_id);
        let raw_receipt = fs::read_to_string(
            store
                .worker_exit_root()
                .join(super::super::marker_name("sess-r2-h4")),
        )
        .unwrap();
        let raw_json: serde_json::Value = serde_json::from_str(&raw_receipt).unwrap();
        assert!(
            raw_json.get("portable_carry").is_none(),
            "R3-M18: WorkerExit JSON must not emit portable_carry: {raw_receipt}"
        );
        assert_eq!(
            store
                .launch_portable_carry
                .lock()
                .get(&("sess-r2-h4".to_owned(), launch_id)),
            Some(&launch_ev_2)
        );
        store
            .record_account_worker_exit_current("sess-r2-h4", &account, launch_id)
            .unwrap();
        assert!(
            !store
                .launch_portable_carry
                .lock()
                .contains_key(&("sess-r2-h4".to_owned(), launch_id))
        );
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn partial_apply_with_stale_historical_key_repairs_and_rejects_stale_disk_inputs() {
        // R3-H3: if auth apply publishes replica-current.json (gen 2, sk-new)
        // and fails before updating canonical runtime/generations/1 (sk-old),
        // carry evidence MUST fail closed before reconciliation, historical
        // launch preparation MUST reconcile canonical runtime to sk-new, and
        // tampering the on-disk key back to sk-old before spawn MUST fail closed.
        let temp = tempfile::tempdir().unwrap();
        let store =
            MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".to_owned()).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&temp.path().join("signer"))
                .unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();

        let prev_pkg = build_deepseek_package("3.6.56");
        let next_pkg = build_deepseek_package("3.6.58");

        let bundle_1 = PortableCredentialBundle {
            portable_schema: prev_pkg.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".into(),
            values: BTreeMap::from([(
                "api_key".into(),
                base64::engine::general_purpose::STANDARD.encode("sk-old"),
            )]),
        };
        let env_1 = seal_envelope(
            &scoped,
            &prev_pkg,
            &signer,
            1,
            ProviderAuthAction::Apply,
            &bundle_1,
        );
        store.apply_auth(&env_1).await.unwrap();
        scoped
            .materialize_bundle_for_envelope(&prev_pkg, &env_1, &bundle_1)
            .unwrap();

        let cred_rel = &prev_pkg.manifest.authentication.credential_files[0].relative_path;
        let hist_key_path = scoped
            .auth_provider_root("matrix-pi-deepseek")
            .join("runtime/generations/1/home")
            .join(cred_rel);
        assert_eq!(fs::read_to_string(&hist_key_path).unwrap(), "sk-old");

        // Simulate partial apply of gen 2 (sk-new): replica-current.json is
        // updated on disk, but canonical runtime/generations/1 still holds sk-old
        // and materialized/current + reconciled-envelope.json did not advance.
        let bundle_2 = PortableCredentialBundle {
            portable_schema: next_pkg.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".into(),
            values: BTreeMap::from([(
                "api_key".into(),
                base64::engine::general_purpose::STANDARD.encode("sk-new"),
            )]),
        };
        let env_2 = seal_envelope(
            &scoped,
            &next_pkg,
            &signer,
            2,
            ProviderAuthAction::Apply,
            &bundle_2,
        );
        crate::machine_plugins::atomic_write(
            &scoped
                .auth_provider_root("matrix-pi-deepseek")
                .join("replica-current.json"),
            &serde_json::to_vec(&env_2).unwrap(),
            0o600,
        )
        .unwrap();

        let retained = |_: &str, digest: &str| -> Result<ProviderPackage> {
            match digest {
                "sha256:old" => Ok(prev_pkg.clone()),
                "sha256:new" => Ok(next_pkg.clone()),
                _ => anyhow::bail!("not installed"),
            }
        };
        let old_binding = WorkerBinding {
            provider: "matrix-pi-deepseek".into(),
            version: "3.6.56".into(),
            digest: "sha256:old".into(),
            generation: 1,
        };
        let cred_paths = vec![cred_rel.clone()];

        // Before launch preparation repairs the incomplete apply, both carry
        // and local launch verification MUST refuse to certify env_2.
        assert!(
            scoped
                .portable_replica_carry_evidence_with(&next_pkg, &old_binding, 1, &retained)
                .is_err()
        );
        assert!(
            scoped
                .portable_replica_local_carry_evidence_for("matrix-pi-deepseek", 1, &cred_paths)
                .is_err()
        );

        // Historical launch preparation (gen 1 under active env_2) MUST repair
        // the canonical projection to sk-new before producing launch evidence.
        let (_home, evidence) = scoped
            .prepare_launch_auth_home_admitted(
                "matrix-pi-deepseek",
                &next_pkg,
                1,
                "sha256:new",
                None,
            )
            .unwrap();
        let evidence = evidence.expect("named portable evidence");
        assert_eq!(fs::read_to_string(&hist_key_path).unwrap(), "sk-new");
        let full = scoped
            .portable_replica_carry_evidence_with(&next_pkg, &old_binding, 1, &retained)
            .unwrap();
        assert_eq!(evidence, full);

        // If the projected on-disk key drifts back to sk-old before spawn,
        // begin_and_spawn_contained_account_worker MUST fail closed!
        fs::write(&hist_key_path, "sk-old").unwrap();
        let launch: crate::runtime_wire::StartSession = serde_json::from_value(serde_json::json!({
            "session_id": "sess-r3-h3",
            "provider": "matrix-pi-deepseek",
            "provider_account_id": account.as_str(),
            "provider_version": "3.6.58",
            "provider_generation_digest": "sha256:new",
            "provider_auth_generation": 1,
            "cwd": "/tmp",
            "generation": "worker"
        }))
        .unwrap();
        let mut spawned = false;
        let err = store
            .begin_and_spawn_contained_account_worker(
                &launch,
                None,
                None,
                Some(&evidence),
                None,
                |_| {
                    spawned = true;
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(
            !spawned,
            "spawn must never proceed with drifted key on disk"
        );
        assert!(
            err.to_string().contains("credentials changed"),
            "unexpected error: {err:#}"
        );
    }
}
