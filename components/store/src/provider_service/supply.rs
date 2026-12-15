//! P9 envelopes use a distinct reader version. Both AEAD and the Service
//! signature bind `projection_schema` (the complete supply binding).
use super::*;

impl ProviderAuthService {
    pub fn sign_pi_launch(&self, proof: &[u8]) -> Result<String> {
        ensure!(
            !self.account_id.is_default() && self.recipient_key.is_none(),
            "invalid Pi account scope"
        );
        let mut message = b"matrix-pi-launch-v1\n".to_vec();
        message.extend_from_slice(proof);
        self.signer
            .sign_namespaced(PROVIDER_AUTH_SIGNATURE_NAMESPACE, &message)
    }

    pub fn seal_pi_supply(
        &self,
        machine: &str,
        generation: u64,
        projection: &str,
        plaintext: Option<&[u8]>,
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
        let action = if plaintext.is_some() {
            ProviderAuthAction::Apply
        } else {
            ProviderAuthAction::Wipe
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
        self.encrypt_replica(recipient, envelope, plaintext.unwrap_or_default())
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
