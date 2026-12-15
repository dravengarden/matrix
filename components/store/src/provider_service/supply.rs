//! P9 envelopes use a distinct reader version. Both AEAD and the Service
//! signature bind `projection_schema` (the complete supply binding).
use super::*;

// The vault derives its scope and lineage from one typed projection. Callers
// cannot independently choose the serialized payload or a different lineage.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Issuer {
    runtime: String,
    provider_key: String,
    credential_schema: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    supply_v1: Issuer,
    backend: String,
    owner: String,
    account: String,
    custody: String,
    generation: u64,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Projection {
    binding: Scope,
    descriptor_digest: String,
    account_id: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Credential {
    issuer: Issuer,
    account: String,
    owner: String,
    audience: String,
    token: String,
}

pub struct PiVaultTarget {
    projection: Projection,
    audience: String,
}
impl PiVaultTarget {
    pub fn checked(
        projection: &str,
        descriptor: &crate::supply_descriptor::Verified,
    ) -> Result<Self> {
        ensure!(projection.len() <= 4096, "oversized Pi projection");
        let projection: Projection = serde_json::from_str(projection)?;
        let scope = &projection.binding;
        let issuer = &scope.supply_v1;
        ensure!(
            issuer.runtime == "pi"
                && issuer.provider_key == descriptor.key()
                && issuer.credential_schema == descriptor.schema()
                && scope.backend == descriptor.backend()?
                && scope.custody == "portable"
                && scope.generation > 0
                && !scope.owner.is_empty()
                && projection.descriptor_digest == descriptor.digest(),
            "invalid Pi vault target"
        );
        let audience = descriptor
            .endpoint(projection.account_id.as_deref())?
            .to_string();
        Ok(Self {
            projection,
            audience,
        })
    }

    fn lineage(&self) -> Result<String> {
        let mut p = self.projection.clone();
        p.binding.generation = 0;
        Ok(serde_json::to_string(&p)?)
    }

    fn validate(&self, account: &ProviderAccountId, key: &Credential) -> Result<()> {
        let scope = &self.projection.binding;
        ensure!(
            scope.account == account.as_str()
                && key.account == scope.account
                && key.owner == scope.owner
                && key.issuer == scope.supply_v1
                && key.audience == self.audience
                && !key.token.is_empty()
                && key.token.len() <= 8192
                && key.token.bytes().all(|b| b.is_ascii_graphic())
                && !key.token.starts_with("sk-ant-")
                && !key.token.starts_with("ya29."),
            "Pi credential binding mismatch"
        );
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PiRecord {
    generation: u64,
    lineage: String,
    projection: String,
    payload: Option<Vec<u8>>,
}

impl ProviderAuthService {
    fn pi_aad(&self) -> Result<Vec<u8>> {
        ensure!(
            !self.account_id.is_default() && self.recipient_key.is_none(),
            "expected named account"
        );
        Ok(serde_json::to_vec(&(
            "matrix-pi-vault-v1",
            self.account_id.as_str(),
        ))?)
    }

    // Callers hold the same account lock through CAS, signing or sealing.
    fn pi_head(&self) -> Result<Option<PiRecord>> {
        let path = self.root.join("pi-v1.vault");
        let aad = self.pi_aad()?;
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(path.symlink_metadata()?.is_file(), "invalid Pi vault");
        let encrypted = fs::read(path)?;
        ensure!(encrypted.len() > 24, "truncated Pi vault");
        let (nonce, ciphertext) = encrypted.split_at(24);
        let bytes = XChaCha20Poly1305::new(Key::from_slice(&self.vault_key))
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|error| {
                vault_failure("authenticate");
                anyhow::anyhow!("invalid Pi vault: {error}")
            })?;
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    fn write_pi_head(&self, record: &PiRecord) -> Result<()> {
        let nonce = random_bytes::<24>()?;
        let ciphertext = XChaCha20Poly1305::new(Key::from_slice(&self.vault_key))
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &serde_json::to_vec(record)?,
                    aad: &self.pi_aad()?,
                },
            )
            .map_err(|error| {
                vault_failure("encrypt");
                anyhow::anyhow!("encrypting Pi vault failed: {error}")
            })?;
        let mut bytes = nonce.to_vec();
        bytes.extend(ciphertext);
        atomic_write(&self.root.join("pi-v1.vault"), &bytes, 0o600)
    }

    pub fn enroll_pi(&self, target: &PiVaultTarget, token: &str) -> Result<()> {
        let scope = &target.projection.binding;
        let credential = Credential {
            issuer: scope.supply_v1.clone(),
            account: scope.account.clone(),
            owner: scope.owner.clone(),
            audience: target.audience.clone(),
            token: token.into(),
        };
        target.validate(&self.account_id, &credential)?;
        let generation = scope.generation;
        let lineage = target.lineage()?;
        let projection = serde_json::to_string(&target.projection)?;
        let payload = serde_json::to_vec(&credential)?;
        let _lock = self.providers.write();
        let previous = self.pi_head()?;
        ensure!(
            previous.as_ref().is_none_or(|old| old.lineage == lineage)
                && previous
                    .as_ref()
                    .map_or(0, |old| old.generation)
                    .checked_add(1)
                    == Some(generation)
                && !payload.is_empty()
                && !lineage.is_empty()
                && projection.len() <= 4096,
            "Pi custody conflict"
        );
        self.write_pi_head(&PiRecord {
            generation,
            lineage,
            projection,
            payload: Some(payload),
        })
    }

    /// Return `(generation, audience_url)` bound in the encrypted Pi vault
    /// without exposing the secret token, or `None` if unenrolled or wiped.
    pub fn pi_bound_audience(&self) -> Result<Option<(u64, String)>> {
        let _lock = self.providers.read();
        let Some(head) = self.pi_head()? else {
            return Ok(None);
        };
        let Some(bytes) = head.payload.as_deref() else {
            return Ok(None);
        };
        let credential: Credential = serde_json::from_slice(bytes)?;
        Ok(Some((head.generation, credential.audience)))
    }

    /// Return the current active Pi vault credential generation, or `None` if
    /// unenrolled or wiped.
    pub fn pi_current_generation(&self) -> Result<Option<u64>> {
        let _lock = self.providers.read();
        let Some(head) = self.pi_head()? else {
            return Ok(None);
        };
        Ok(head.payload.is_some().then_some(head.generation))
    }

    /// Enroll or rotate a Tier 3 Custom Endpoint credential before any DB write.
    /// Validates target and token first; computes `origin_changed` from the
    /// vault-bound audience; permits `descriptor_digest` updates on the same
    /// origin at `generation + 1`; requires explicit owner confirmation when
    /// origin changes; supports idempotent retry of the exact committed state.
    pub fn enroll_or_rotate_custom_pi(
        &self,
        target: &PiVaultTarget,
        token: &str,
        owner_confirmed_origin_change: bool,
    ) -> Result<bool> {
        let scope = &target.projection.binding;
        let credential = Credential {
            issuer: scope.supply_v1.clone(),
            account: scope.account.clone(),
            owner: scope.owner.clone(),
            audience: target.audience.clone(),
            token: token.into(),
        };
        target.validate(&self.account_id, &credential)?;
        let generation = scope.generation;
        let lineage = target.lineage()?;
        let projection = serde_json::to_string(&target.projection)?;
        let payload = serde_json::to_vec(&credential)?;
        ensure!(
            !payload.is_empty() && !lineage.is_empty() && projection.len() <= 4096,
            "Pi custody conflict"
        );
        let new_origin = url::Url::parse(&target.audience)?
            .origin()
            .ascii_serialization();
        let _lock = self.providers.write();
        let Some(previous) = self.pi_head()? else {
            ensure!(generation == 1, "Pi custody conflict");
            self.write_pi_head(&PiRecord {
                generation,
                lineage,
                projection,
                payload: Some(payload),
            })?;
            return Ok(false);
        };
        if previous.generation == generation
            && previous.projection == projection
            && previous.payload.as_deref() == Some(payload.as_slice())
        {
            return Ok(false);
        }
        let old: Projection = serde_json::from_str(&previous.projection)?;
        let old_bytes = previous
            .payload
            .as_deref()
            .context("revoked Pi credential")?;
        let old_cred: Credential = serde_json::from_slice(old_bytes)?;
        let old_origin = url::Url::parse(&old_cred.audience)?
            .origin()
            .ascii_serialization();
        let origin_changed = old_origin != new_origin;
        ensure!(
            old.binding.owner == scope.owner
                && old.binding.account == scope.account
                && old.binding.supply_v1 == scope.supply_v1
                && scope.supply_v1.credential_schema == "ordinary-api-key-v1"
                && previous.generation.checked_add(1) == Some(generation),
            "Pi custody conflict"
        );
        if origin_changed {
            ensure!(
                owner_confirmed_origin_change,
                "origin change requires explicit owner confirmation"
            );
        }
        self.write_pi_head(&PiRecord {
            generation,
            lineage,
            projection,
            payload: Some(payload),
        })?;
        Ok(origin_changed)
    }

    /// Rebind a Tier 3 Custom Endpoint after an origin change. Requires explicit
    /// owner confirmation, the same `owner/account/provider_key/ordinary` schema,
    /// a different lineage, and a strictly incremented credential generation.
    pub fn rotate_pi_origin(
        &self,
        target: &PiVaultTarget,
        token: &str,
        owner_confirmed: bool,
    ) -> Result<()> {
        ensure!(
            owner_confirmed,
            "origin change requires explicit owner confirmation"
        );
        let scope = &target.projection.binding;
        let credential = Credential {
            issuer: scope.supply_v1.clone(),
            account: scope.account.clone(),
            owner: scope.owner.clone(),
            audience: target.audience.clone(),
            token: token.into(),
        };
        target.validate(&self.account_id, &credential)?;
        let generation = scope.generation;
        let lineage = target.lineage()?;
        let projection = serde_json::to_string(&target.projection)?;
        let payload = serde_json::to_vec(&credential)?;
        let _lock = self.providers.write();
        let previous = self.pi_head()?.context("missing Pi custody")?;
        let old: Projection = serde_json::from_str(&previous.projection)?;
        ensure!(
            old.binding.owner == scope.owner
                && old.binding.account == scope.account
                && old.binding.supply_v1 == scope.supply_v1
                && scope.supply_v1.credential_schema == "ordinary-api-key-v1"
                && previous.lineage != lineage
                && previous.generation.checked_add(1) == Some(generation)
                && !payload.is_empty()
                && projection.len() <= 4096,
            "invalid Pi origin rotation"
        );
        self.write_pi_head(&PiRecord {
            generation,
            lineage,
            projection,
            payload: Some(payload),
        })
    }

    fn current_pi(&self, generation: u64, projection: &str) -> Result<PiRecord> {
        let record = self.pi_head()?.context("missing Pi custody")?;
        ensure!(
            generation == record.generation && record.projection == projection,
            "stale or mismatched Pi custody"
        );
        Ok(record)
    }

    /// Derive the ledger key, recipient and proof from the same launch bytes.
    /// The signed frame cannot leave the vault without a committed reservation.
    pub async fn sign_pi_launch(
        &self,
        db: &crate::store::Store,
        registry_revision: i64,
        launch: &[u8],
    ) -> Result<String> {
        #[derive(Deserialize)]
        struct Dispatch {
            projection: Projection,
            operation_id: String,
            machine_key: String,
        }
        let request: Dispatch = serde_json::from_slice(launch)?;
        let scope = &request.projection.binding;
        let projection = serde_json::to_string(&request.projection)?;
        let verify = || -> Result<()> {
            ensure!(
                scope.account == self.account_id.as_str()
                    && !request.machine_key.is_empty()
                    && self
                        .current_pi(scope.generation, &projection)?
                        .payload
                        .is_some(),
                "revoked or mismatched Pi credential"
            );
            Ok(())
        };
        {
            let _guard = self.providers.read();
            verify()?;
        }
        let partition = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&("supply_v1", scope))?)
        );
        let digest = format!("{:x}", Sha256::digest(launch));
        let proof = serde_json::to_vec(&("matrix.supply_v1", partition, "launch", &digest))?;
        db.reserve_pi_dispatch(
            &scope.owner,
            registry_revision,
            &scope.account,
            &request.operation_id,
            &format!("{:x}", Sha256::digest(&request.machine_key)),
            &digest,
        )
        .await?;
        // Do not hold a synchronous lock over SQL. A concurrent rotation
        // invalidates the signature and leaves the operation consumed.
        let _guard = self.providers.read();
        verify()?;
        self.sign_pi_frame(b"matrix-pi-launch-v1\n", &proof)
    }

    pub fn sign_pi_lookup(
        &self,
        generation: u64,
        lineage: &str,
        recovery: bool,
        proof: &[u8],
    ) -> Result<String> {
        let _guard = self.providers.read();
        let head = self.pi_head()?.context("missing Pi custody")?;
        ensure!(
            head.payload.is_some()
                && head.lineage == lineage
                && generation > 0
                && (generation == head.generation || (recovery && generation < head.generation)),
            "unauthorized Pi generation"
        );
        self.sign_pi_frame(b"matrix-pi-lookup-v1\n", proof)
    }

    fn sign_pi_frame(&self, domain: &[u8], proof: &[u8]) -> Result<String> {
        ensure!(
            !self.account_id.is_default() && self.recipient_key.is_none(),
            "invalid Pi account scope"
        );
        let mut message = domain.to_vec();
        message.extend_from_slice(proof);
        self.signer
            .sign_namespaced(PROVIDER_AUTH_SIGNATURE_NAMESPACE, &message)
    }

    pub fn seal_pi_supply(
        &self,
        machine: &str,
        target: &PiVaultTarget,
        wipe: bool,
    ) -> Result<SealedProviderAuth> {
        let generation = target.projection.binding.generation;
        let projection = serde_json::to_string(&target.projection)?;
        ensure!(
            !self.account_id.is_default() && generation > 0 && self.recipient_key.is_none(),
            "expected named supply account"
        );
        ensure!(
            !projection.is_empty()
                && projection.len() <= 4096
                && !projection.chars().any(char::is_control),
            "invalid supply projection"
        );
        let recipient = decode_fixed::<32>(machine, "Machine encryption public key")?;
        let _lock = self.providers.write();
        let mut record = self.current_pi(generation, &projection)?;
        ensure!(
            record.lineage == target.lineage()?
                && target.projection.binding.account == self.account_id.as_str(),
            "wrong Pi vault lineage"
        );
        if let Some(bytes) = &record.payload {
            target.validate(&self.account_id, &serde_json::from_slice(bytes)?)?;
        }
        if wipe {
            record.payload = None;
            self.write_pi_head(&record)?;
        }
        let plaintext = if wipe {
            &[][..]
        } else {
            record.payload.as_deref().context("revoked Pi credential")?
        };
        let action = if wipe {
            ProviderAuthAction::Wipe
        } else {
            ProviderAuthAction::Apply
        };
        let envelope = SealedProviderAuth {
            envelope_schema: 3,
            provider_id: "matrix-pi".to_owned(),
            account_id: self.account_id.clone(),
            auth_generation: generation,
            auth_contract_fingerprint: format!("{:x}", Sha256::digest(projection.as_bytes())),
            projection_schema: projection,
            action,
            ephemeral_public_key: String::new(),
            nonce: String::new(),
            ciphertext: String::new(),
            service_public_key: self.signer.public_key().to_owned(),
            signature: String::new(),
        };
        self.encrypt_replica(recipient, envelope, plaintext)
    }
    pub(super) fn encrypt_replica(
        &self,
        recipient: [u8; 32],
        mut envelope: SealedProviderAuth,
        plaintext: &[u8],
    ) -> Result<SealedProviderAuth> {
        let ephemeral = StaticSecret::from(random_bytes::<32>()?);
        let ephemeral_public = PublicKey::from(&ephemeral);
        let shared = ephemeral.diffie_hellman(&PublicKey::from(recipient));
        ensure!(
            shared.as_bytes().iter().any(|byte| *byte != 0),
            "Machine encryption public key is non-contributory"
        );
        let key = derive_seal_key(shared.as_bytes());
        let nonce = random_bytes::<24>()?;
        envelope.ephemeral_public_key =
            base64::engine::general_purpose::STANDARD.encode(ephemeral_public.as_bytes());
        envelope.nonce = base64::engine::general_purpose::STANDARD.encode(nonce);
        let ciphertext = XChaCha20Poly1305::new(Key::from_slice(&key))
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &provider_auth_aad(&envelope),
                },
            )
            .map_err(|error| {
                vault_failure("seal");
                anyhow::anyhow!("sealing Provider credentials failed: {error}")
            })?;
        envelope.ciphertext = base64::engine::general_purpose::STANDARD.encode(ciphertext);
        envelope.signature = self
            .signer
            .sign_namespaced(PROVIDER_AUTH_SIGNATURE_NAMESPACE, &envelope.proof())?;
        Ok(envelope)
    }
}

#[cfg(test)]
#[test]
fn pi_vault_refuses_foreign_payload_before_sealing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let service = ProviderAuthService::open(root.path())?;
    let account = "11111111-1111-4111-8111-111111111111";
    let vault = service.account(&serde_json::from_value(serde_json::json!(account))?)?;
    let descriptor = crate::supply_descriptor::cloudflare()?;
    let mut projection = serde_json::json!({"binding":{"supply_v1":{"runtime":"pi","provider_key":"cloudflare-workers-ai","credential_schema":"ordinary-api-key-v1"},"backend":"pi.openai_chat","owner":"owner","account":account,"custody":"portable","generation":1},"descriptor_digest":"a".repeat(64),"account_id":"0123456789abcdef0123456789abcdef"});
    assert!(PiVaultTarget::checked(&projection.to_string(), &descriptor).is_err());
    projection["descriptor_digest"] = serde_json::json!(descriptor.digest());
    assert!(
        PiVaultTarget::checked(
            &projection.to_string(),
            &crate::supply_descriptor::builtin("deepseek")?
        )
        .is_err()
    );
    let target = PiVaultTarget::checked(&projection.to_string(), &descriptor)?;
    assert!(vault.enroll_pi(&target, "sk-ant-fixture").is_err());
    vault.enroll_pi(&target, "opaque")?;
    let recipient = "CQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    vault.seal_pi_supply(recipient, &target, false)?;
    let mut record = vault.pi_head()?.unwrap();
    let original = record.payload.clone().unwrap();
    for key in ["issuer", "audience", "owner", "account"] {
        let mut credential: Credential = serde_json::from_slice(&original)?;
        match key {
            "issuer" => credential.issuer.provider_key = "second".into(),
            "audience" => credential.audience = "https://second.example/api".into(),
            "owner" => credential.owner = "other".into(),
            _ => credential.account = "other".into(),
        }
        record.payload = Some(serde_json::to_vec(&credential)?);
        vault.write_pi_head(&record)?;
        assert!(vault.seal_pi_supply(recipient, &target, false).is_err());
    }
    Ok(())
}
