//! Service custody is an explicit grant. Only a sealed envelope crosses the line.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use provider_plugins::{Destination, Signer};
use std::{
    io::Write,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Stdio},
};

pub(super) struct SigningKey {
    path: PathBuf,
    public: String,
    program: PathBuf,
}
impl SigningKey {
    pub fn open(path: PathBuf) -> Result<Self> {
        ensure!(
            path.is_absolute()
                && path.symlink_metadata()?.is_file()
                && path.metadata()?.permissions().mode() & 0o077 == 0,
            "private signing key required"
        );
        let program = std::env::split_paths(&std::env::var_os("PATH").context("missing PATH")?)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("ssh-keygen"))
            .find(|file| file.is_file())
            .context("missing signer")?;
        let out = Command::new(&program)
            .env_clear()
            .args(["-y", "-P", "", "-f"])
            .arg(&path)
            .stdin(Stdio::null())
            .output()?;
        let public = String::from_utf8(out.stdout)?
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        ensure!(
            out.status.success() && public.starts_with("ssh-ed25519 "),
            "invalid signer"
        );
        Ok(Self {
            path,
            public,
            program,
        })
    }
}
impl Signer for SigningKey {
    fn public_key(&self) -> String {
        self.public.clone()
    }
    fn sign(&self, namespace: &str, proof: &[u8]) -> provider_plugins::Result<String> {
        let err = "signing failed";
        let mut child = Command::new(&self.program)
            .env_clear()
            .args(["-Y", "sign", "-n", namespace, "-f"])
            .arg(&self.path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| err)?;
        let result = child.stdin.take().ok_or(err)?.write_all(proof);
        let out = child.wait_with_output().map_err(|_| err)?;
        if result.is_err() || !out.status.success() {
            return Err(err);
        }
        String::from_utf8(out.stdout).map_err(|_| err)
    }
}
impl Login {
    pub fn portable(&self) -> bool {
        self.signer.is_some()
    }
    pub fn ready(&self) -> bool {
        self.current().is_some() && self.live.lock().unwrap().installed
    }

    pub fn recipient(&self, key: Option<&str>) {
        let mut live = self.live.lock().unwrap();
        live.line = getrandom::u64().unwrap_or_default();
        live.recipient = key.and_then(|s| STANDARD.decode(s).ok()?.try_into().ok());
    }
    fn pending(&self, row: &Row, live: &Live) -> Result<(Out, provider_plugins::Pending<'_>)> {
        ensure!(
            row.binding == self.binding && live.installed,
            "changed account"
        );
        self.package
            .service_login(
                row.id.clone(),
                self.binding.account_id.clone(),
                row.generation,
                Destination {
                    machine: self.binding.machine.clone(),
                    connection: live.line,
                    recipient: live.recipient.context("no recipient")?,
                    fingerprint: self.binding.fingerprint.clone(),
                },
            )
            .map_err(anyhow::Error::msg)
    }
    pub(super) fn start_portable(
        &self,
        row: &Row,
        live: &mut Live,
        _send: &SendFrame,
    ) -> Result<()> {
        self.pending(row, live)?;
        live.challenge = Some((
            row.id.clone(),
            match self.binding.provider.as_str() {
                "matrix-pi-anthropic" => "https://console.anthropic.com/settings/keys",
                "matrix-pi-openai" => "https://platform.openai.com/api-keys",
                "codex-deepseek" | "deepseek-harness" => "https://platform.deepseek.com/api_keys",
                _ => anyhow::bail!("unsupported key provider"),
            }
            .into(),
            None,
            row.created.saturating_add(900000),
        ));
        self.records.mark(row, "sent")
    }
    pub(super) fn apply_key(
        &self,
        row: &Row,
        live: &mut Live,
        key: &str,
        send: &SendFrame,
    ) -> Result<()> {
        ensure!(key.bytes().all(|b| b.is_ascii_graphic()), "invalid secret");
        let b = &self.binding;
        let candidate = Event::ServiceAuthCandidate {
            request_id: row.id.clone(),
            provider_id: b.provider.clone(),
            account_id: b.account_id.clone(),
            auth_method: b.method.clone(),
            provider_version: b.provider_version.clone(),
            generation_digest: b.generation_digest.clone(),
            auth_contract_fingerprint: b.fingerprint.clone(),
            portable_schema: match b.provider.as_str() {
                "matrix-pi-anthropic" => "anthropic-api-key-v1",
                "matrix-pi-openai" => "openai-api-key-v1",
                "codex-deepseek" | "deepseek-harness" => "deepseek-api-key-v1",
                _ => anyhow::bail!("unsupported key provider"),
            }
            .into(),
            native_identity: None,
            account_label: None,
            bundle: [("api_key".into(), STANDARD.encode(key))].into(),
        };
        let envelope = self.seal(row, live, candidate)?;
        self.apply_envelope(live, envelope, send)
    }
    fn seal(
        &self,
        row: &Row,
        live: &Live,
        candidate: Event,
    ) -> Result<machine_wire::SealedProviderAuth> {
        let (_, pending) = self.pending(row, live)?;
        pending
            .seal(
                &self.binding.machine,
                live.line,
                candidate,
                self.signer.as_ref().context("missing signer")?,
            )
            .map_err(anyhow::Error::msg)
    }
    fn apply_envelope(
        &self,
        live: &mut Live,
        envelope: machine_wire::SealedProviderAuth,
        send: &SendFrame,
    ) -> Result<()> {
        let request_id = nonce()?;
        live.applying = Some(request_id.clone());
        ensure!(
            send(Out::ApplyProviderAuth {
                request_id,
                envelope: Box::new(envelope)
            }),
            "application unconfirmed"
        );
        Ok(())
    }
    pub(super) fn receipt(
        &self,
        route: &Route,
        row: &Row,
        live: &mut Live,
        event: &Event,
    ) -> Result<()> {
        let Event::ProviderAuthReceipt {
            request_id,
            provider_id,
            account_id,
            auth_generation,
            replica_state,
            materialization_state,
            ..
        } = event
        else {
            return Ok(());
        };
        ensure!(
            live.applying.as_ref() == Some(request_id)
                && row.binding == self.binding
                && provider_id == &self.binding.provider
                && account_id == &self.binding.account_id
                && *auth_generation == row.generation,
            "unrelated receipt"
        );
        live.applying = None;
        if *replica_state != machine_wire::ProviderReplicaState::Current
            || *materialization_state != machine_wire::ProviderMaterializationState::Current
        {
            return self.fail(row, live, None);
        }
        let hash = format!("{:x}", Sha256::digest(request_id.as_bytes()));
        self.records.complete(&route.authority, row, hash)?;
        route
            .authority
            .admission(
                &route.scope,
                Some(route.account.as_ref().context("no account")?.admitted),
            )
            .map_err(|_| anyhow::anyhow!("admission unavailable"))?;
        self.generation.store(row.generation, Ordering::Release);
        Ok(())
    }
}
