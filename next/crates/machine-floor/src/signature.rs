//! OpenSSH SSHSIG subset of src/machine_auth.rs at 68e580ad7ad79c634f211474a3e522253b27a265.
//! The Machine signs with Ed25519, SHA-512 and an empty reserved field.
use crate::Refusal;
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256, Sha512};

pub(super) struct Key {
    blob: Vec<u8>,
    verifier: VerifyingKey,
}

fn field(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

impl Key {
    pub fn pinned(key: &str, pin: &str) -> Result<Self, Refusal> {
        let body = key.strip_prefix("ssh-ed25519 ").ok_or(Refusal::Key)?;
        let blob = STANDARD.decode(body).map_err(|_| Refusal::Key)?;
        let raw = blob
            .strip_prefix(b"\0\0\0\x0bssh-ed25519\0\0\0\x20")
            .ok_or(Refusal::Key)?;
        let verifier = VerifyingKey::from_bytes(raw.try_into().map_err(|_| Refusal::Key)?)
            .map_err(|_| Refusal::Key)?;
        if verifier.is_weak() || format!("{:x}", Sha256::digest(&blob)) != pin {
            return Err(Refusal::Key);
        }
        Ok(Self { blob, verifier })
    }

    pub fn verify(&self, proof: &[u8], armor: &str) -> Result<(), Refusal> {
        let raw = armor
            .strip_prefix("-----BEGIN SSH SIGNATURE-----\n")
            .and_then(|s| s.strip_suffix("-----END SSH SIGNATURE-----\n"))
            .ok_or(Refusal::Signature)?;
        let bytes = STANDARD
            .decode(raw.replace('\n', ""))
            .map_err(|_| Refusal::Signature)?;

        // Match the complete fixed header, including the embedded signing key.
        let mut signed = b"SSHSIG".to_vec();
        field(&mut signed, b"cowboy-machine-v1");
        field(&mut signed, b"");
        field(&mut signed, b"sha512");
        let mut header = b"SSHSIG\0\0\0\x01".to_vec();
        field(&mut header, &self.blob);
        header.extend_from_slice(&signed[6..]);
        header.extend_from_slice(b"\0\0\0\x53\0\0\0\x0bssh-ed25519\0\0\0\x40");
        let sig = bytes
            .strip_prefix(header.as_slice())
            .ok_or(Refusal::Signature)?;
        let sig = Signature::from_slice(sig).map_err(|_| Refusal::Signature)?;
        field(&mut signed, &Sha512::digest(proof));
        self.verifier
            .verify_strict(&signed, &sig)
            .map_err(|_| Refusal::Signature)
    }
}
