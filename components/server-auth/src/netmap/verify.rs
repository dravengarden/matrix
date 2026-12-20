use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::{
    ecdsa::{Signature, VerifyingKey, signature::Verifier},
    pkcs8::DecodePublicKey,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{EndpointHints, NetmapEntry, StableNodeIdentity};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PinConfig {
    rp_id: String,
    origin: String,
    keys: Vec<Vec<u8>>,
}

/// WebAuthn relying party, exact origin and one or two distinct DER SPKIs
/// from the root-owned machine floor.
#[derive(Debug, Deserialize)]
#[serde(try_from = "PinConfig")]
pub struct OwnerKeyPins {
    rp_id_hash: [u8; 32],
    origin: String,
    keys: Vec<VerifyingKey>,
}

impl TryFrom<PinConfig> for OwnerKeyPins {
    type Error = anyhow::Error;

    fn try_from(config: PinConfig) -> Result<Self> {
        Self::new(&config.rp_id, &config.origin, config.keys)
    }
}

impl OwnerKeyPins {
    pub fn new(rp_id: &str, origin: &str, keys: Vec<Vec<u8>>) -> Result<Self> {
        ensure!(
            !rp_id.trim().is_empty() && !origin.trim().is_empty(),
            "missing WebAuthn RP ID or origin"
        );
        ensure!(
            (1..=2).contains(&keys.len()),
            "expected one or two owner keys"
        );
        let mut pins = Vec::with_capacity(keys.len());
        for key in keys {
            let pin = VerifyingKey::from_public_key_der(&key).context("invalid owner SPKI")?;
            ensure!(!pins.contains(&pin), "duplicate owner key");
            pins.push(pin);
        }
        Ok(Self {
            rp_id_hash: Sha256::digest(rp_id.as_bytes()).into(),
            origin: origin.to_owned(),
            keys: pins,
        })
    }
}

impl StableNodeIdentity {
    /// Versioned, compact JSON tuple with fixed order, decimal integers
    /// and byte arrays. Independent of map metadata and routing hints.
    pub fn signing_bytes(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(
            "matrix.node-identity.v1",
            &self.node_id,
            &self.role,
            &self.pubkey_p256_spki,
            self.generation,
        ))?)
    }
}

impl EndpointHints {
    /// Bind dynamic hints to one enrollment even when a key is reused.
    pub fn signing_bytes(&self, identity: &StableNodeIdentity) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(
            "matrix.endpoint-hints.v1",
            &identity.node_id,
            identity.generation,
            &self.lan_ips,
            self.tailnet_ip,
            &self.edge_hostname,
            "sealing.x25519",
            self.sealing_pubkey_hint,
            self.issued_at_ms,
        ))?)
    }
}

// WebAuthn clients can supply additional fields. Verify the signature
// against the original bytes, never a re-serialized projection.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientData {
    #[serde(rename = "type")]
    ceremony: String,
    challenge: String,
    origin: String,
    #[serde(default)]
    cross_origin: bool,
    top_origin: Option<String>,
}

pub(super) fn verify_identity(pins: &OwnerKeyPins, entry: &NetmapEntry) -> Result<VerifyingKey> {
    let identity = &entry.identity;
    ensure!(
        !identity.node_id.trim().is_empty() && !identity.role.trim().is_empty(),
        "missing node id or role"
    );
    let assertion = &entry.owner_assertion;
    let client: ClientData = serde_json::from_slice(&assertion.client_data_json)?;
    ensure!(client.ceremony == "webauthn.get", "wrong WebAuthn ceremony");
    ensure!(
        client.origin == pins.origin
            && !client.cross_origin
            && client
                .top_origin
                .as_ref()
                .is_none_or(|origin| origin == &pins.origin),
        "untrusted WebAuthn origin"
    );
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(identity.signing_bytes()?));
    ensure!(client.challenge == challenge, "wrong identity challenge");

    let data = &assertion.authenticator_data;
    // RP ID hash, flags and a four-byte signature counter, then extensions.
    ensure!(
        data.len() >= 37 && data[..32] == pins.rp_id_hash,
        "invalid authenticator data or RP ID"
    );
    const UP_UV: u8 = 0x01 | 0x04;
    ensure!(
        data[32] & UP_UV == UP_UV,
        "owner presence and verification required"
    );
    let signature = Signature::from_der(&assertion.signature_der)?;
    let mut signed = data.clone();
    signed.extend_from_slice(&Sha256::digest(&assertion.client_data_json));
    ensure!(
        pins.keys
            .iter()
            .any(|pin| pin.verify(&signed, &signature).is_ok()),
        "assertion not signed by a pinned owner"
    );
    VerifyingKey::from_public_key_der(&identity.pubkey_p256_spki).context("invalid node SPKI")
}

pub(super) fn verify_hints(node: &VerifyingKey, entry: &NetmapEntry) -> Result<()> {
    let hints = entry.hints.signing_bytes(&entry.identity)?;
    let signature = Signature::from_slice(&entry.hints_signature)?;
    node.verify(&hints, &signature)
        .context("untrusted endpoint hints")
}
