//! Named portable accounts: a Service-held secret committed at account scope
//! (never a Machine grant) and sealed to every enrolled Machine on demand.
//! Subscription Providers commit their sign-in here the same way; native-only
//! Providers (Claude) stay fenced out by `portable_credentials_allowed`.

use super::*;

// Reserved schema names can only narrow access. Only the exact signed
// provider mapping and its known schema pair can authorize a protected scope.
fn reserved_schema(schema: &str) -> bool {
    schema
        .split(['-', '_', '.'])
        .any(|part| part == "anthropic")
        || schema.starts_with("claude-code-auth")
        || schema.starts_with("claude-config")
}

fn protected_schemas(backend: &str) -> Option<(&'static str, &'static str)> {
    match backend {
        "matrix-pi.anthropic" => Some(("anthropic-api-key-v1", "matrix-pi-anthropic-env-v1")),
        "claude-code.anthropic" => Some(("claude-code-auth-v1", "claude-config-v1")),
        _ => None,
    }
}

fn supported_projection(provider: &str, schema: &str, projection: &str) -> bool {
    use cowboy_provider_sdk::backend::legacy_backend;
    match legacy_backend(provider).and_then(protected_schemas) {
        Some(pair) => (schema, projection) == pair,
        None => !reserved_schema(schema) && !reserved_schema(projection),
    }
}

impl StoredProviderAuthentication {
    // Keep metadata for explicit logout. Never use an old Apply as evidence
    // of current custody, even when its original status was Ready.
    pub(super) fn retired(&self) -> bool {
        self.action == ProviderAuthAction::Apply
            && (!supported_projection(
                &self.provider_id,
                &self.portable_schema,
                &self.projection_schema,
            ) || crate::provider_account::portable_credentials_allowed(
                &self.account_id,
                &self.provider_id,
            )
            .is_err())
    }

    pub(super) fn require_legacy_admission(&self) -> Result<()> {
        ensure!(!self.retired(), "retired portable credential");
        ensure!(
            self.promotion_commitment.is_none(),
            "Provider grant requires current journal admission"
        );
        Ok(())
    }

    pub(super) fn status(&self) -> ProviderAuthenticationStatus {
        let retired = self.retired();
        ProviderAuthenticationStatus {
            provider_id: self.provider_id.clone(),
            account_id: self.account_id.clone(),
            recipient_key: self.recipient_key.clone(),
            auth_generation: self.auth_generation,
            authentication_state: if retired {
                ServiceAuthenticationState::Error
            } else {
                self.authentication_state
            },
            distribution_state: if retired {
                ServiceDistributionState::None
            } else {
                self.distribution_state
            },
            auth_contract_fingerprint: self.auth_contract_fingerprint.clone(),
            authentication_scope: self.portable_schema.clone(),
            portable_schema: self.portable_schema.clone(),
            projection_schema: self.projection_schema.clone(),
            account_label: if retired {
                None
            } else {
                self.account_label.clone()
            },
            updated_at_ms: self.updated_at_ms,
        }
    }
}

impl ProviderAuthService {
    pub fn supported_authentication(provider: &str, auth: &AuthenticationContract) -> bool {
        if !supported_projection(provider, &auth.portable_schema, &auth.projection_schema) {
            return false;
        }
        if provider != "matrix-pi-anthropic" {
            return true;
        }
        let [method] = auth.methods.as_slice() else {
            return false;
        };
        auth.required
            && auth.refresh == RefreshOwnership::Service
            && method.id == "api-key"
            && method.flow == cowboy_provider_sdk::AuthFlow::SecretInput
            && matches!(&method.executor, cowboy_provider_sdk::AuthExecutor::SecretInputV1 { bundle_key, .. } if bundle_key == "api_key")
    }

    /// Backend method declarations cannot introduce another protected
    /// scope behind a benign top-level authentication contract.
    pub fn supported_backend_schema(backend: &str, schema: &str) -> bool {
        match protected_schemas(backend) {
            Some((expected, _)) => schema == expected,
            None => !reserved_schema(schema),
        }
    }

    /// Durable status for delivery and Plugin reconciliation, including wipes.
    pub fn replica_status(&self, provider_id: &str) -> Option<ProviderAuthenticationStatus> {
        self.providers
            .read()
            .get(provider_id)
            .filter(|stored| !stored.retired())
            .map(StoredProviderAuthentication::status)
    }

    /// Explicit revocation must include retired credentials even though they
    /// are absent from delivery inventory. Exclude transient login attempts.
    pub fn wipe_scope_statuses(&self) -> Vec<ProviderAuthenticationStatus> {
        self.providers
            .read()
            .values()
            .map(StoredProviderAuthentication::status)
            .collect()
    }

    pub(super) fn require_portable_packages(&self, packages: &[ProviderPackage]) -> Result<()> {
        for package in packages {
            ensure!(
                Self::supported_authentication(
                    &package.manifest.id,
                    &package.manifest.authentication
                ),
                "forbidden credential schema"
            );
            crate::provider_account::portable_credentials_allowed(
                &self.account_id,
                &package.manifest.id,
            )
            .map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }

    /// Commit a named account's credential (an entered key, a subscription
    /// sign-in or a migrated native profile) for every member of its scope,
    /// as a generation above `floor`: the account's native login generations,
    /// so no vault generation ever names a native profile on any Machine.
    pub fn commit_account(
        &self,
        packages: &[ProviderPackage],
        bundle: &PortableCredentialBundle,
        requested_provider_id: &str,
        floor: u64,
    ) -> Result<Vec<ProviderAuthenticationStatus>> {
        ensure!(
            !self.account_id.is_default() && self.recipient_key.is_none(),
            "account credentials require a named account vault"
        );
        self.commit_scope(packages, bundle, None, requested_provider_id, (None, floor))
    }

    /// Lookup-only: an untrusted observation or admission recheck must never
    /// create a named account vault. Only the root vault resolves accounts.
    #[must_use]
    pub fn existing_account(&self, account: &ProviderAccountId) -> Option<Arc<Self>> {
        if !self.account_id.is_default() || account.is_default() {
            return None;
        }
        self.accounts.lock().get(account).cloned()
    }

    /// Durable account-scope entries of every opened named account. These
    /// are portable credentials (or their wipes); Machine-bound native grants
    /// live in nested scopes and are excluded.
    #[must_use]
    pub fn portable_account_statuses(&self) -> Vec<ProviderAuthenticationStatus> {
        if !self.account_id.is_default() {
            return Vec::new();
        }
        let accounts: Vec<_> = self.accounts.lock().values().cloned().collect();
        accounts
            .iter()
            .flat_map(|account| account.replica_statuses())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deepseek_packages() -> Vec<ProviderPackage> {
        [
            include_str!("../../../../plugins/claude-deepseek/provider.json"),
            include_str!("../../../../plugins/codex-deepseek/provider.json"),
            include_str!("../../../../plugins/deepseek-harness/provider.json"),
        ]
        .into_iter()
        .map(|source| {
            let source: cowboy_provider_sdk::StandardProviderSource =
                serde_json::from_str(source).unwrap();
            cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap()
        })
        .collect()
    }

    fn key_bundle(packages: &[ProviderPackage], key: &str) -> PortableCredentialBundle {
        PortableCredentialBundle {
            portable_schema: packages[0].manifest.authentication.portable_schema.clone(),
            method_id: "api-key".into(),
            values: BTreeMap::from([(
                "api_key".into(),
                base64::engine::general_purpose::STANDARD.encode(key),
            )]),
        }
    }

    fn protected_package(provider: &str, schema: &str) -> ProviderPackage {
        let mut source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../../plugins/matrix-pi-anthropic/provider.json"),
        )
        .unwrap();
        source.id = provider.into();
        source.authentication.portable_schema = schema.into();
        if provider == "fixture" {
            source.authentication.projection_schema = "fixture-env-v1".into();
        }
        cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap()
    }

    // Reproduce a pre-fix record with authentic ciphertext, including the
    // commitment in the authenticated data for operation-bound grants.
    fn retained_apply(
        scope: &ProviderAuthService,
        package: &ProviderPackage,
        commitment: Option<String>,
    ) {
        let provider = &package.manifest.id;
        let fingerprint = &package.manifest.compatibility.auth_contract_fingerprint;
        let bundle = key_bundle(std::slice::from_ref(package), "sk-ant-api03-fixture");
        let plaintext = serde_json::to_vec(&bundle).unwrap();
        let (nonce, ciphertext) = scope
            .seal_vault(provider, 1, fingerprint, &plaintext, commitment.as_deref())
            .unwrap();
        let stored = StoredProviderAuthentication {
            vault_schema: scope.vault_schema(),
            provider_id: provider.clone(),
            account_id: scope.account_id.clone(),
            recipient_key: scope.recipient_key.clone(),
            promotion_commitment: commitment,
            auth_generation: 1,
            authentication_state: ServiceAuthenticationState::Ready,
            distribution_state: ServiceDistributionState::Pending,
            auth_contract_fingerprint: fingerprint.clone(),
            portable_schema: bundle.portable_schema,
            projection_schema: package.manifest.authentication.projection_schema.clone(),
            action: ProviderAuthAction::Apply,
            nonce,
            ciphertext,
            account_label: None,
            updated_at_ms: now_ms(),
        };
        scope
            .replace_locked(&mut scope.providers.write(), stored)
            .unwrap();
    }

    #[test]
    fn unmapped_anthropic_scope_refuses_save_adoption_and_delivery() {
        let root = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(root.path()).unwrap();
        let id: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let account = service.account(&id).unwrap();
        let pi = protected_package("matrix-pi-anthropic", "anthropic-api-key-v1");
        let packages = [pi, protected_package("fixture", "anthropic-api-key-v1")];
        let bundle = key_bundle(&packages, "sk-ant-api03-fixture");
        let provider = "matrix-pi-anthropic";
        assert!(
            account
                .commit_account(&packages, &bundle, provider, 0)
                .is_err()
        );
        assert!(account.status("fixture").is_none());
        account
            .commit_account(&packages[..1], &bundle, provider, 0)
            .unwrap();
        assert!(account.adopt_shared_scope(&packages).unwrap().is_empty());
        assert!(account.status("fixture").is_none());
        retained_apply(&account, &packages[1], None);
        let key = base64::engine::general_purpose::STANDARD.encode([7; 32]);
        assert!(account.seal_for_delivery(provider, &key, true).is_ok());
        assert!(account.seal_for_delivery("fixture", &key, true).is_err());
        assert!(account.replica_status("fixture").is_none());
        for schema in [
            "anthropic-oauth-v99",
            "anthropic.subscription",
            "claude-code-auth-v1",
        ] {
            let mut auth = packages[1].manifest.authentication.clone();
            auth.portable_schema = schema.into();
            assert!(!ProviderAuthService::supported_authentication(
                "fixture", &auth
            ));
        }
    }

    #[test]
    fn pi_journal_grant_rejects_unsupported_schema_but_allows_wipe() {
        use crate::store::provider_accounts::grants::{Phase, Receipt};
        let root = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(root.path()).unwrap();
        let id: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let key = base64::engine::general_purpose::STANDARD.encode([7; 32]);
        let grant = service.account(&id).unwrap().machine_grant(&key).unwrap();
        let provider = "matrix-pi-anthropic";
        let package = protected_package(provider, "anthropic-oauth-v2");
        let bundle = key_bundle(std::slice::from_ref(&package), "sk-ant-api03-fixture");
        let identity_fingerprint = "a".repeat(64);
        let intent = Receipt {
            operation_id: "login".into(),
            account_id: id,
            provider_id: provider.into(),
            machine_id: "ovh".into(),
            recipient_fingerprint: crate::digest::hex_sha256(key.as_bytes()),
            candidate_fingerprint: grants::candidate_fingerprint(
                &package,
                &bundle,
                &identity_fingerprint,
            )
            .unwrap(),
            identity_fingerprint,
            expected_generation: 0,
            registry_revision: 1,
            phase: Phase::Prepared,
        };
        let error = grant
            .commit_grant(&package, &bundle, &intent)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "forbidden credential schema");
        assert!(grant.status(provider).is_none());
        let hash = intent.commitment().unwrap();
        retained_apply(&grant, &package, Some(hash.clone()));
        let error = grant
            .seal_snapshot(provider, &key, Some((&hash, 1)), true)
            .unwrap_err();
        assert_eq!(error.to_string(), "retired portable credential");
        grant.logout(provider).unwrap();
        let wipe = grant.seal_for_delivery(provider, &key, false).unwrap();
        assert_eq!(wipe.action, ProviderAuthAction::Wipe);
    }

    #[test]
    fn pi_refuses_oauth_before_save_and_before_sealing_legacy_state() {
        let root = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(root.path()).unwrap();
        let id: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let account = service.account(&id).unwrap();
        let provider = "matrix-pi-anthropic";
        let mut packages = [protected_package(provider, "anthropic-api-key-v1")];
        let commit = |packages: &[ProviderPackage]| {
            account.commit_shared(
                packages,
                &key_bundle(packages, "sk-ant-api03-fixture"),
                None,
                provider,
                Some(0),
            )
        };
        let schema = packages[0].manifest.authentication.portable_schema.clone();
        packages[0].manifest.authentication.portable_schema = "anthropic-oauth-v2".into();
        assert!(commit(&packages).is_err());
        assert!(account.status(provider).is_none());
        packages[0].manifest.authentication.portable_schema = schema;
        commit(&packages).unwrap();
        account
            .providers
            .write()
            .get_mut(provider)
            .unwrap()
            .portable_schema = "anthropic-oauth-v2".into();
        assert_eq!(
            account.status(provider).unwrap().authentication_state,
            ServiceAuthenticationState::Error
        );
        let key = base64::engine::general_purpose::STANDARD.encode([7; 32]);
        assert!(account.seal_for_delivery(provider, &key, true).is_err());
    }

    #[test]
    fn a_portable_account_key_lives_at_account_scope_and_seals_to_any_machine() {
        let root = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(root.path()).unwrap();
        let packages = deepseek_packages();
        let id: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        assert!(service.existing_account(&id).is_none());
        let account = service.account(&id).unwrap();
        let statuses = account
            .commit_shared(
                &packages,
                &key_bundle(&packages, "sk-named"),
                None,
                "codex-deepseek",
                Some(0),
            )
            .unwrap();
        assert_eq!(statuses.len(), 3);
        assert!(statuses.iter().all(|status| status.account_id == id
            && status.recipient_key.is_none()
            && status.auth_generation == 1));
        // The default account is untouched; nothing falls back to it.
        assert!(service.status("codex-deepseek").is_none());
        assert_eq!(service.portable_account_statuses().len(), 3);
        assert!(Arc::ptr_eq(
            &service.existing_account(&id).unwrap(),
            &account
        ));
        for seed in [7_u8, 9] {
            let machine = PublicKey::from(&StaticSecret::from([seed; 32]));
            let key = base64::engine::general_purpose::STANDARD.encode(machine.as_bytes());
            let envelope = account.seal_for_machine("claude-deepseek", &key).unwrap();
            assert_eq!(envelope.account_id, id);
            assert_eq!(envelope.envelope_schema, 2);
            assert_eq!(envelope.action, ProviderAuthAction::Apply);
            assert_eq!(envelope.auth_generation, 1);
        }
        // Registration holds the exact Ready account generation.
        assert!(
            account
                .with_scheduling_generation("deepseek-harness", true, Some(1), || ())
                .is_ok()
        );
        assert!(
            account
                .with_scheduling_generation("deepseek-harness", true, Some(2), || ())
                .is_err()
        );
        drop(account);
        drop(service);
        let reopened = ProviderAuthService::open(root.path()).unwrap();
        assert_eq!(reopened.portable_account_statuses().len(), 3);
    }

    #[test]
    fn a_later_scope_member_adopts_a_named_account_key_but_never_a_grant() {
        let root = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(root.path()).unwrap();
        let packages = deepseek_packages();
        let id: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let account = service.account(&id).unwrap();
        account
            .commit_shared(
                &packages[..2],
                &key_bundle(&packages, "sk-named"),
                None,
                "claude-deepseek",
                Some(0),
            )
            .unwrap();
        let adopted = account.adopt_shared_scope(&packages).unwrap();
        assert_eq!(adopted.len(), 1);
        assert_eq!(adopted[0].provider_id, "deepseek-harness");
        assert_eq!(adopted[0].account_id, id);
        assert_eq!(adopted[0].auth_generation, 1);
        let machine = PublicKey::from(&StaticSecret::from([5_u8; 32]));
        let grant = account
            .machine_grant(&base64::engine::general_purpose::STANDARD.encode(machine.as_bytes()))
            .unwrap();
        assert!(grant.adopt_shared_scope(&packages).unwrap().is_empty());
    }

    #[test]
    fn native_login_providers_cannot_hold_a_named_portable_key() {
        let root = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(root.path()).unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../../plugins/claude-code/provider.json"),
        )
        .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let id: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        assert!(
            service
                .account(&id)
                .unwrap()
                .require_portable_packages(std::slice::from_ref(&package))
                .is_err()
        );
    }

    #[test]
    fn a_subscription_sign_in_is_one_account_lineage_above_native_generations() {
        let root = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(root.path()).unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../../../../plugins/codex/provider.json")).unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let bundle = |token: &str| PortableCredentialBundle {
            portable_schema: "codex-auth-v1".into(),
            method_id: "chatgpt".into(),
            values: BTreeMap::from([(
                "auth_json".into(),
                base64::engine::general_purpose::STANDARD.encode(token),
            )]),
        };
        let id: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let account = service.account(&id).unwrap();
        let packages = std::slice::from_ref(&package);
        // The account signed in natively up to generation 12 somewhere.
        let first = account
            .commit_account(packages, &bundle("{\"t\":1}"), "codex", 12)
            .unwrap();
        assert_eq!(first[0].auth_generation, 13);
        assert!(first[0].recipient_key.is_none());
        assert!(service.status("codex").is_none());
        // Every Machine receives the same account-scope credential.
        for seed in [3_u8, 4] {
            let machine = PublicKey::from(&StaticSecret::from([seed; 32]));
            let key = base64::engine::general_purpose::STANDARD.encode(machine.as_bytes());
            let envelope = account.seal_for_machine("codex", &key).unwrap();
            assert_eq!(
                (envelope.account_id.clone(), envelope.auth_generation),
                (id.clone(), 13)
            );
        }
        // Two Machines refresh generation 13: only one wins, the other is stale.
        let winner = account
            .compare_and_swap_refresh(packages, &bundle("{\"t\":2}"), "codex", 13)
            .unwrap();
        assert!(
            matches!(winner, ProviderAuthRefreshResult::Updated(ref s) if s[0].auth_generation == 14)
        );
        let loser = account
            .compare_and_swap_refresh(packages, &bundle("{\"t\":3}"), "codex", 13)
            .unwrap();
        assert_eq!(
            loser,
            ProviderAuthRefreshResult::Stale {
                current_generation: 14
            }
        );
        // A later sign-in stays above the floor and the lineage.
        let again = account
            .commit_account(packages, &bundle("{\"t\":4}"), "codex", 12)
            .unwrap();
        assert_eq!(again[0].auth_generation, 15);
        assert!(service.account(&ProviderAccountId::default()).is_err());
        assert!(
            ProviderAuthService::open(root.path()).err().is_some(),
            "the vault stays owned by one instance"
        );
    }

    #[test]
    fn antigravity_portable_auth_is_named_and_refreshes_one_shared_generation() {
        let root = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(root.path()).unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../../plugins/antigravity/provider.json"),
        )
        .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let packages = std::slice::from_ref(&package);
        let id: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let account = service.account(&id).unwrap();
        let bundle = |value: &str| PortableCredentialBundle {
            portable_schema: "antigravity-auth-v1".into(),
            method_id: "google-account".into(),
            values: BTreeMap::from([(
                "oauth_token".into(),
                base64::engine::general_purpose::STANDARD.encode(value),
            )]),
        };
        let first = account
            .commit_account(packages, &bundle("synthetic-first"), "antigravity", 12)
            .unwrap();
        assert_eq!(first[0].auth_generation, 13);
        assert!(service.status("antigravity").is_none());
        let winner = account
            .compare_and_swap_refresh(packages, &bundle("synthetic-renewed"), "antigravity", 13)
            .unwrap();
        assert!(
            matches!(winner, ProviderAuthRefreshResult::Updated(ref statuses) if statuses[0].auth_generation == 14)
        );
        assert_eq!(
            account
                .compare_and_swap_refresh(packages, &bundle("synthetic-stale"), "antigravity", 13)
                .unwrap(),
            ProviderAuthRefreshResult::Stale {
                current_generation: 14
            },
        );
        for seed in [3_u8, 4] {
            let machine = PublicKey::from(&StaticSecret::from([seed; 32]));
            let key = base64::engine::general_purpose::STANDARD.encode(machine.as_bytes());
            let envelope = account.seal_for_machine("antigravity", &key).unwrap();
            assert_eq!(envelope.account_id, id);
            assert_eq!(envelope.auth_generation, 14);
        }
        assert!(
            service
                .commit_shared(packages, &bundle("synthetic"), None, "antigravity", None)
                .is_err()
        );
    }
}
