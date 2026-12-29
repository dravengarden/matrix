//! Protocol 81 native command and schema-two sealing adapted from Matrix
//! 68e580ad7ad79c634f211474a3e522253b27a265, wire and store/provider_service.
//! No transport, secret storage or automatic fallback. The caller supplies a
//! committed, single-use login request and its authenticated connection.
use crate::{Package, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use machine_wire::NativeIdentity;
use machine_wire::{
    MachineCommand, MachineEvent, ProviderAccountId, ProviderAuthAction, SealedProviderAuth,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x25519_dalek::{EphemeralSecret, PublicKey};
use zeroize::{Zeroize, Zeroizing};

pub struct Native {
    request_id: String,
    provider: String,
    account_id: ProviderAccountId,
    spec: Spec,
}
#[derive(Serialize)]
struct Spec {
    generation: u64,
    method: String,
    provider_version: String,
    generation_digest: String,
}

pub struct Destination {
    pub machine: String,
    pub connection: u64,
    pub recipient: [u8; 32],
    pub fingerprint: String,
}

pub struct Pending<'a> {
    package: &'a Package,
    request: Native,
    destination: Destination,
}

impl Package {
    /// No service-side secret is returned on this path.
    pub fn login(
        &self,
        request_id: String,
        account_id: ProviderAccountId,
        generation: u64,
    ) -> Result<Native> {
        if !self.allows("login")
            || account_id.is_default()
            || generation == 0
            || request_id.is_empty()
            || request_id.len() > 160
            || !request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err("login: expected grant, request and named generation");
        }
        Ok(Native {
            request_id,
            provider: self.manifest.id.clone(),
            account_id,
            spec: Spec {
                generation,
                method: self.program.method.clone(),
                provider_version: self.manifest.version.clone(),
                generation_digest: self.desired.release.artifact_digest.clone(),
            },
        })
    }
    /// Separate host decision. Never infer custody from a failed native login.
    pub fn service_login(
        &self,
        request_id: String,
        account_id: ProviderAccountId,
        generation: u64,
        destination: Destination,
    ) -> Result<(MachineCommand, Pending<'_>)> {
        if !self.allows("service_login")
            || destination.machine.is_empty()
            || destination.connection == 0
            || destination.fingerprint.is_empty()
            || destination.fingerprint.contains(['\r', '\n'])
        {
            return Err("service login not authorized");
        }
        let request = self.login(request_id, account_id, generation)?;
        Ok((
            MachineCommand::BeginLogin {
                request_id: request.request_id.clone(),
                provider: request.provider.clone(),
                account_id: request.account_id.clone(),
                auth_method: Some(request.spec.method.clone()),
            },
            Pending {
                package: self,
                request,
                destination,
            },
        ))
    }
}

pub struct ProfileCheck {
    login: Native,
    machine: String,
    fingerprint: String,
    query: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Event { event: ProfileEvent },
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum ProfileEvent {
    NativeProfileCompleted {
        profile: Profile,
    },
    NativeProfileObserved {
        request_id: String,
        profile: Option<Profile>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    provider_id: String,
    account_id: ProviderAccountId,
    request_id: String,
    generation: u64,
    method: String,
    provider_version: String,
    generation_digest: String,
    auth_contract_fingerprint: String,
    identity: NativeIdentity,
}

impl Native {
    /// Local frames until the wire subset includes native login. After a
    /// disconnect restore the committed request with track, never start again.
    pub fn track(self, machine: String, fingerprint: String) -> Result<ProfileCheck> {
        if machine.is_empty() || fingerprint.is_empty() {
            return Err("missing profile binding");
        }
        Ok(ProfileCheck {
            login: self,
            machine,
            fingerprint,
            query: None,
        })
    }
    pub fn begin(
        self,
        machine: String,
        fingerprint: String,
    ) -> Result<(serde_json::Value, ProfileCheck)> {
        let frame = serde_json::json!({"type":"command","command":{"command":"begin_native_login","request_id":self.request_id,
            "provider":self.provider,"account_id":self.account_id,"spec":self.spec}});
        Ok((frame, self.track(machine, fingerprint)?))
    }
}
impl ProfileCheck {
    pub fn query(&mut self, id: String) -> Result<serde_json::Value> {
        if id.is_empty() || id.len() > 160 || id == self.login.request_id {
            return Err("invalid observation request");
        }
        let frame = serde_json::json!({"type":"command","command":{"command":"query_native_profile","request_id":id,
            "provider":self.login.provider,"account_id":self.login.account_id,"generation":self.login.spec.generation,"login_request_id":self.login.request_id}});
        self.query = Some(id);
        Ok(frame)
    }
    /// Return evidence to the authority. This is never admission by itself.
    /// `package` names the version and digest of an adopted sign-in, if they
    /// are known from its own record. Otherwise they are those of this package.
    pub fn evidence(
        &self,
        machine: &str,
        bytes: &[u8],
        package: Option<(&str, &str)>,
    ) -> Result<NativeIdentity> {
        if self.machine != machine {
            return Err("unexpected profile source");
        }
        let Reply::Event { event } =
            actor_contract::decode(bytes).map_err(|_| "invalid profile frame")?;
        let p = match event {
            ProfileEvent::NativeProfileCompleted { profile } if self.query.is_none() => profile,
            ProfileEvent::NativeProfileObserved {
                request_id,
                profile: Some(profile),
            } if self.query.as_ref() == Some(&request_id) => profile,
            _ => return Err("profile unconfirmed"),
        };
        let l = &self.login;
        let (version, digest) =
            package.unwrap_or((&l.spec.provider_version, &l.spec.generation_digest));
        let valid = |v: &str| {
            !v.is_empty() && v.len() <= 512 && v.trim() == v && !v.chars().any(char::is_control)
        };
        if p.provider_id != l.provider
            || p.account_id != l.account_id
            || p.request_id != l.request_id
            || p.generation != l.spec.generation
            || p.method != l.spec.method
            || p.provider_version != version
            || p.generation_digest != digest
            || p.auth_contract_fingerprint != self.fingerprint
            || !valid(&p.identity.authority)
            || !valid(&p.identity.subject)
            || p.identity.tenant.as_deref().is_some_and(|v| !valid(v))
        {
            return Err("profile binding mismatch");
        }
        Ok(p.identity)
    }
}

pub trait Signer {
    fn public_key(&self) -> String;
    fn sign(&self, namespace: &str, proof: &[u8]) -> Result<String>;
}

impl Pending<'_> {
    /// Consume the request even on uncertainty. A caller may only deliver on
    /// the same enrolled connection after its final native admission check.
    pub fn seal(
        self,
        machine: &str,
        connection: u64,
        event: MachineEvent,
        signer: &impl Signer,
    ) -> Result<SealedProviderAuth> {
        let MachineEvent::ServiceAuthCandidate {
            request_id,
            provider_id,
            account_id,
            auth_method,
            provider_version,
            generation_digest,
            auth_contract_fingerprint,
            portable_schema,
            bundle,
            native_identity: None,
            ..
        } = event
        else {
            return Err("expected service candidate");
        };
        struct Values(std::collections::BTreeMap<String, String>);
        impl Drop for Values {
            fn drop(&mut self) {
                for value in self.0.values_mut() {
                    value.zeroize();
                }
            }
        }
        let values = Values(bundle);
        let bundle = &values.0;
        let expected = self.request;
        let dest = self.destination;
        if machine != dest.machine
            || connection != dest.connection
            || request_id != expected.request_id
            || provider_id != expected.provider
            || account_id != expected.account_id
            || auth_method != expected.spec.method
            || provider_version != expected.spec.provider_version
            || generation_digest != expected.spec.generation_digest
            || auth_contract_fingerprint != dest.fingerprint
            || portable_schema != self.package.program.portable_schema
        {
            return Err("candidate binding mismatch");
        }
        if bundle.is_empty()
            || bundle.len() > 128
            || bundle.iter().any(|(k, v)| {
                k.is_empty()
                    || k.len() > 256
                    || v.is_empty()
                    || v.len() > 1048576
                    || STANDARD.decode(v).map(Zeroizing::new).is_err()
            })
        {
            return Err("invalid candidate bundle");
        }
        #[derive(Serialize)]
        struct Bundle<'a> {
            portable_schema: String,
            method_id: String,
            values: &'a std::collections::BTreeMap<String, String>,
        }
        let plain = Zeroizing::new(
            serde_json::to_vec(&Bundle {
                portable_schema,
                method_id: auth_method,
                values: bundle,
            })
            .map_err(|_| "bundle encoding")?,
        );
        if plain.len() > 1048576 {
            return Err("oversized bundle");
        }
        let ephemeral = EphemeralSecret::random_from_rng(rand_core::OsRng);
        let ephemeral_public_key = STANDARD.encode(PublicKey::from(&ephemeral).as_bytes());
        let shared = ephemeral.diffie_hellman(&PublicKey::from(dest.recipient));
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
        getrandom::fill(&mut nonce).map_err(|_| "randomness unavailable")?;
        let auth_generation = expected.spec.generation;
        // The candidate above proves the full signed login contract. The
        // Machine verifies the sealed projection against the contract with
        // native-only recipes removed, pinned in the approved program.
        let auth_contract_fingerprint = self
            .package
            .program
            .portable_fingerprint
            .clone()
            .unwrap_or(auth_contract_fingerprint);
        let projection_schema = self.package.program.projection_schema.clone();
        let aad = format!(
            "2\n{provider_id}\n{auth_generation}\n{auth_contract_fingerprint}\n{projection_schema}\napply\n{}\n",
            account_id.as_str()
        );
        let ciphertext = STANDARD.encode(
            XChaCha20Poly1305::new((&*key).into())
                .encrypt(
                    (&nonce).into(),
                    Payload {
                        msg: &plain,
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
            "apply",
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
            action: ProviderAuthAction::Apply,
            ephemeral_public_key,
            nonce,
            ciphertext,
            service_public_key,
            signature,
        })
    }
}
