//! Schema-two envelope: one credential encrypted to one enrolled Machine and
//! signed over every field that affects its routing. Used by a fresh sign-in
//! and by every later delivery from the account vault.
use crate::{Result, Signer};
use base64::{Engine, engine::general_purpose::STANDARD};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use machine_wire::{ProviderAccountId, ProviderAuthAction, SealedProviderAuth};
use sha2::{Digest, Sha256};
use x25519_dalek::{EphemeralSecret, PublicKey};
use zeroize::Zeroizing;

/// The random bytes of `ids` in the form that the key exchange asks for.
pub(crate) struct Random;
impl rand_core::CryptoRng for Random {}
impl rand_core::RngCore for Random {
    fn next_u32(&mut self) -> u32 {
        rand_core::impls::next_u32_via_fill(self)
    }
    fn next_u64(&mut self) -> u64 {
        rand_core::impls::next_u64_via_fill(self)
    }
    fn fill_bytes(&mut self, bytes: &mut [u8]) {
        ids::fill(bytes).expect("randomness unavailable");
    }
    fn try_fill_bytes(&mut self, bytes: &mut [u8]) -> std::result::Result<(), rand_core::Error> {
        self.fill_bytes(bytes);
        Ok(())
    }
}

pub struct Sealing {
    pub provider_id: String,
    pub account_id: ProviderAccountId,
    pub auth_generation: u64,
    pub auth_contract_fingerprint: String,
    pub projection_schema: String,
    pub action: ProviderAuthAction,
    pub recipient: [u8; 32],
}

pub fn seal(what: Sealing, plain: &[u8], signer: &impl Signer) -> Result<SealedProviderAuth> {
    let Sealing {
        provider_id,
        account_id,
        auth_generation,
        auth_contract_fingerprint,
        projection_schema,
        action,
        recipient,
    } = what;
    let action_name = match action {
        ProviderAuthAction::Apply => "apply",
        ProviderAuthAction::Wipe => "wipe",
    };
    if (action == ProviderAuthAction::Wipe) != plain.is_empty() {
        return Err("a wipe carries no credential");
    }
    let ephemeral = EphemeralSecret::random_from_rng(Random);
    let ephemeral_public_key = STANDARD.encode(PublicKey::from(&ephemeral).as_bytes());
    let shared = ephemeral.diffie_hellman(&PublicKey::from(recipient));
    if !shared.was_contributory() {
        return Err("invalid recipient");
    }
    let key = Zeroizing::new(<[u8; 32]>::from(
        Sha256::new()
            .chain_update(b"cowboy-provider-auth-seal-v1\0")
            .chain_update(shared.as_bytes())
            .finalize(),
    ));
    let mut nonce = [0; 24];
    ids::fill(&mut nonce).map_err(|_| "randomness unavailable")?;
    let aad = format!(
        "2\n{provider_id}\n{auth_generation}\n{auth_contract_fingerprint}\n{projection_schema}\n{action_name}\n{}\n",
        account_id.as_str()
    );
    let ciphertext = STANDARD.encode(
        XChaCha20Poly1305::new((&*key).into())
            .encrypt(
                (&nonce).into(),
                Payload {
                    msg: plain,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| "seal failed")?,
    );
    let nonce = STANDARD.encode(nonce);
    let mut proof = String::from("cowboy-provider-auth-envelope-v1\n");
    for field in [
        "2",
        &provider_id,
        &auth_generation.to_string(),
        &auth_contract_fingerprint,
        &projection_schema,
        action_name,
        &ephemeral_public_key,
        &nonce,
        &ciphertext,
        account_id.as_str(),
    ] {
        proof.push_str(&format!("{}:{field}\n", field.len()));
    }
    let service_public_key = signer.public_key();
    let signature = signer.sign("cowboy-provider-auth-v1", proof.as_bytes())?;
    if service_public_key.is_empty() || signature.is_empty() {
        return Err("missing signature");
    }
    Ok(SealedProviderAuth {
        envelope_schema: 2,
        provider_id,
        account_id,
        auth_generation,
        auth_contract_fingerprint,
        projection_schema,
        action,
        ephemeral_public_key,
        nonce,
        ciphertext,
        service_public_key,
        signature,
    })
}
