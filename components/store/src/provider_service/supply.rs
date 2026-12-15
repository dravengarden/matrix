//! P9 envelopes use a distinct reader version. Both AEAD and the Service
//! signature bind `projection_schema` (the complete supply binding).
use super::*;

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
                record_failure(
                    SignalCode::CowboyProviderVaultFailed,
                    "authenticate",
                    "AeadError",
                );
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
                record_failure(
                    SignalCode::CowboyProviderVaultFailed,
                    "encrypt",
                    "AeadError",
                );
                anyhow::anyhow!("encrypting Pi vault failed: {error}")
            })?;
        let mut bytes = nonce.to_vec();
        bytes.extend(ciphertext);
        atomic_write(&self.root.join("pi-v1.vault"), &bytes, 0o600)
    }

    pub fn enroll_pi(
        &self,
        generation: u64,
        lineage: String,
        projection: String,
        payload: Vec<u8>,
    ) -> Result<()> {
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

    fn current_pi(&self, generation: u64, projection: &str) -> Result<PiRecord> {
        let record = self.pi_head()?.context("missing Pi custody")?;
        ensure!(
            generation == record.generation && record.projection == projection,
            "stale or mismatched Pi custody"
        );
        Ok(record)
    }

    pub fn sign_pi_launch(
        &self,
        generation: u64,
        projection: &str,
        proof: &[u8],
    ) -> Result<String> {
        let _lock = self.providers.read();
        ensure!(
            self.current_pi(generation, projection)?.payload.is_some(),
            "revoked Pi credential"
        );
        self.sign_pi_frame(b"matrix-pi-launch-v1\n", proof)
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
        generation: u64,
        projection: &str,
        wipe: bool,
    ) -> Result<SealedProviderAuth> {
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
        let mut record = self.current_pi(generation, projection)?;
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
            projection_schema: projection.to_owned(),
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
                record_failure(SignalCode::CowboyProviderVaultFailed, "seal", "AeadError");
                anyhow::anyhow!("sealing Provider credentials failed: {error}")
            })?;
        envelope.ciphertext = base64::engine::general_purpose::STANDARD.encode(ciphertext);
        envelope.signature = self
            .signer
            .sign_namespaced(PROVIDER_AUTH_SIGNATURE_NAMESPACE, &envelope.proof())?;
        Ok(envelope)
    }
}
