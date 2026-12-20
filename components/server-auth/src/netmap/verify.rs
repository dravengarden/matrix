use anyhow::{Context, Result, ensure};
use p256::{
    ecdsa::{Signature, VerifyingKey, signature::Verifier},
    pkcs8::DecodePublicKey,
};
use serde::Deserialize;

use super::{EndpointHints, NetmapEntry, StableNodeIdentity};

/// One or two distinct DER SPKIs from the root-owned machine floor.
#[derive(Debug, Deserialize)]
#[serde(try_from = "Vec<Vec<u8>>")]
pub struct OwnerKeyPins(Vec<VerifyingKey>);

impl TryFrom<Vec<Vec<u8>>> for OwnerKeyPins {
    type Error = anyhow::Error;

    fn try_from(keys: Vec<Vec<u8>>) -> Result<Self> {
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
        Ok(Self(pins))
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

pub(super) fn verify_entry(pins: &OwnerKeyPins, entry: &NetmapEntry) -> Result<()> {
    let identity = &entry.identity;
    ensure!(!identity.role.trim().is_empty(), "missing node role");
    let bytes = identity.signing_bytes()?;
    let signature =
        Signature::from_slice(&entry.owner_signature).context("invalid owner signature")?;
    ensure!(
        pins.0
            .iter()
            .any(|pin| pin.verify(&bytes, &signature).is_ok()),
        "identity not signed by a pinned owner"
    );

    let node = VerifyingKey::from_public_key_der(&identity.pubkey_p256_spki)
        .context("invalid node SPKI")?;
    let hints = entry.hints.signing_bytes(identity)?;
    let signature =
        Signature::from_slice(&entry.hints_signature).context("invalid hint signature")?;
    node.verify(&hints, &signature)
        .context("untrusted endpoint hints")
}
