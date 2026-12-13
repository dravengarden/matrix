//! Explicit launches consume two independent one-shot descriptors. This reader
//! never signs a frame, opens the Machine private key, or accepts environment trust.
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use std::io::Read;
use uuid::Uuid;

const DOMAIN: &str = "cowboy.worker.launch-scope.v1";
const LIMIT: usize = 32768;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerLaunchScopeV1 {
    pub version: u16,
    pub launch: Uuid,
    pub session_id: String,
    pub agent_no: u32,
    pub generation: String,
    pub provider: String,
    pub provider_version: String,
    pub provider_generation_digest: String,
    pub provider_account_id: crate::provider_account::ProviderAccountId,
    pub provider_auth_generation: u64,
    pub provider_credential_auth_generation: u64,
    pub backend_id: String,
    pub custody: cowboy_provider_sdk::backend::Custody,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trust {
    launch: Uuid,
    public_key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    scope: WorkerLaunchScopeV1,
    signature: String,
}

impl WorkerLaunchScopeV1 {
    fn proof(&self) -> Result<Vec<u8>> {
        let mut message = DOMAIN.as_bytes().to_vec();
        message.push(0);
        message.extend_from_slice(self.launch.as_bytes());
        message.extend(serde_json::to_vec(self)?);
        Ok(message)
    }

    pub fn matches(&self, args: &super::super::WorkerArgs, selector: &str) -> bool {
        self.session_id == args.session_id
            && self.generation == args.generation
            && self.provider == args.provider
            && self.provider_version == args.provider_version
            && self.provider_generation_digest == args.provider_generation_digest
            && self.provider_account_id == args.provider_account_id
            && Some(self.provider_auth_generation) == args.provider_auth_generation
            && Some(self.provider_credential_auth_generation)
                == args
                    .provider_credential_auth_generation
                    .or(args.provider_auth_generation)
            && self.backend_id == selector
    }
}

pub fn read_scope(mut input: impl Read, trust: impl Read) -> Result<WorkerLaunchScopeV1> {
    let mut bytes = Vec::new();
    trust.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "oversized launch reservation");
    let trust: Trust = serde_json::from_slice(&bytes).context("missing launch reservation")?;
    ensure!(
        !trust.launch.is_nil() && trust.public_key.len() <= 2048,
        "invalid launch reservation"
    );
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let size = u32::from_be_bytes(header) as usize;
    ensure!(size > 0 && size <= LIMIT, "invalid scope frame size");
    let mut data = vec![0; size];
    input.read_exact(&mut data)?;
    ensure!(input.read(&mut header)? == 0, "unexpected launch trailer");
    let frame: Frame = serde_json::from_slice(&data)?;
    let s = frame.scope;
    ensure!(
        s.version == 1
            && s.launch == trust.launch
            && s.agent_no > 0
            && !s.session_id.is_empty()
            && !s.generation.is_empty()
            && !s.provider_version.is_empty()
            && !s.provider_generation_digest.is_empty()
            && !s.provider_account_id.is_default()
            && s.provider_auth_generation > 0
            && s.provider_credential_auth_generation >= s.provider_auth_generation
            && cowboy_provider_sdk::backend::backend_parts(&s.backend_id)
                .is_some_and(|(runtime, _)| runtime == s.provider),
        "invalid launch scope"
    );
    ensure!(
        crate::machine_auth::verify_namespaced(
            &trust.public_key,
            DOMAIN,
            &s.proof()?,
            &frame.signature
        )?,
        "launch signature mismatch"
    );
    Ok(s)
}

#[cfg(test)]
pub(super) fn exercise() {
    let dir = tempfile::tempdir().unwrap();
    let signer = crate::machine_auth::MachineIdentity::load_or_create(dir.path()).unwrap();
    let scope = WorkerLaunchScopeV1 {
        version: 1,
        launch: Uuid::new_v4(),
        agent_no: 2,
        session_id: "s".into(),
        generation: "worker".into(),
        provider: "claude-code".into(),
        provider_version: "1.0.0".into(),
        provider_generation_digest: "release".into(),
        provider_account_id: Uuid::new_v4().to_string().try_into().unwrap(),
        provider_auth_generation: 1,
        provider_credential_auth_generation: 2,
        backend_id: "claude-code.anthropic".into(),
        custody: cowboy_provider_sdk::backend::Custody::MachineNative,
    };
    let trust = |id| {
        serde_json::to_vec(&serde_json::json!({"public_key":signer.public_key(),"launch":id}))
            .unwrap()
    };
    let signature = signer
        .sign_namespaced(DOMAIN, &scope.proof().unwrap())
        .unwrap();
    let encode = |frame: &WorkerLaunchScopeV1| {
        let raw =
            serde_json::to_vec(&serde_json::json!({"scope":frame,"signature":signature})).unwrap();
        [
            u32::try_from(raw.len()).unwrap().to_be_bytes().to_vec(),
            raw,
        ]
        .concat()
    };
    let mut raw = encode(&scope);
    let reservation = trust(scope.launch);
    assert_eq!(read_scope(&raw[..], &reservation[..]).unwrap(), scope);
    assert!(read_scope(&raw[..], &trust(Uuid::new_v4())[..]).is_err());
    assert!(read_scope(&raw[..raw.len() - 1], &reservation[..]).is_err());
    raw.push(0);
    assert!(read_scope(&raw[..], &reservation[..]).is_err());
    let mut oversized = reservation.clone();
    oversized.resize(4097, b' ');
    assert!(read_scope(&encode(&scope)[..], &oversized[..]).is_err());
    let mut forged = scope;
    forged.custody = cowboy_provider_sdk::backend::Custody::Portable;
    assert!(read_scope(&encode(&forged)[..], &reservation[..]).is_err());
}
