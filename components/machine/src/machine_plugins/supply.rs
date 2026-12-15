//! A separate reader and on-disk domain for P9. Legacy envelopes retain
//! their exact signature, generation and projection paths.
use super::*;
use crate::supply::{
    custody::{Enrolled, Lookup, Operation, Projection},
    descriptor::{Verified, builtin},
};

impl MachinePluginStore {
    pub async fn apply_auth(
        &self,
        envelope: &SealedProviderAuth,
    ) -> Result<PluginInventoryReceipt> {
        if envelope.provider_id == "matrix-pi" || envelope.envelope_schema == 3 {
            return self.apply_pi_replica(envelope);
        }
        self.check_custody(envelope)?;
        if self.account_id.is_default() && !envelope.account_id.is_default() {
            let mut scoped = self.clone();
            scoped.account_id = envelope.account_id.clone();
            scoped.auth_root = self
                .auth_base
                .join("accounts")
                .join(scoped.account_id.as_str());
            return scoped.apply_scoped_auth(envelope).await;
        }
        self.apply_scoped_auth(envelope).await
    }
}

impl MachinePluginStore {
    fn verify_pi_replica(&self, e: &SealedProviderAuth, d: &Verified) -> Result<Projection> {
        use crate::machine_auth::{
            PROVIDER_AUTH_SIGNATURE_NAMESPACE, validate_public_key, verify_namespaced,
        };
        ensure!(
            e.envelope_schema == 3
                && e.provider_id == "matrix-pi"
                && !e.account_id.is_default()
                && (self.account_id.is_default() || self.account_id == e.account_id)
                && e.projection_schema.len() <= 4096,
            "invalid Pi envelope"
        );
        let pin = self.auth_base.join("service.pub");
        ensure!(
            pin.symlink_metadata()?.is_file()
                && validate_public_key(&fs::read_to_string(pin)?)?
                    == validate_public_key(&e.service_public_key)?
                && verify_namespaced(
                    &e.service_public_key,
                    PROVIDER_AUTH_SIGNATURE_NAMESPACE,
                    &e.proof(),
                    &e.signature
                )?,
            "untrusted Pi envelope"
        );
        let projection: Projection = serde_json::from_str(&e.projection_schema)?;
        ensure!(
            projection.binding.generation == e.auth_generation
                && projection.binding.account == e.account_id.as_str()
                && format!("{:x}", Sha256::digest(e.projection_schema.as_bytes()))
                    == e.auth_contract_fingerprint,
            "supply identity mismatch"
        );
        projection.check(d)?;
        Ok(projection)
    }
    fn pi_marker(&self, projection: &Projection) -> Result<std::path::PathBuf> {
        let b = &projection.binding;
        let key = Sha256::digest(serde_json::to_vec(&(&b.owner, &b.account))?);
        Ok(self
            .auth_base
            .join("supply_v1")
            .join(format!("current-{key:x}")))
    }

    fn read_pi_marker(&self, expected: &Projection) -> Result<Option<(Projection, bool)>> {
        let path = self.pi_marker(expected)?;
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(path.symlink_metadata()?.is_file(), "invalid Pi marker");
        Ok(Some(serde_json::from_slice(&fs::read(path)?)?))
    }

    fn pi_current(&self, expected: &Projection) -> Result<Option<(u64, bool)>> {
        let Some((mut stored, revoked)) = self.read_pi_marker(expected)? else {
            return Ok(None);
        };
        let generation = stored.binding.generation;
        stored.binding.generation = expected.binding.generation;
        ensure!(generation > 0 && stored == *expected, "wrong Pi lineage");
        Ok(Some((generation, revoked)))
    }

    fn require_current_pi(&self, expected: &Projection, recovery: bool) -> Result<()> {
        let (current, revoked) = self.pi_current(expected)?.context("missing Pi marker")?;
        let generation = expected.binding.generation;
        ensure!(
            !revoked && (generation == current || (recovery && generation < current)),
            "obsolete Pi generation"
        );
        Ok(())
    }

    // Advance first, under the replica lock. A crash between the two writes
    // blocks both old and new dispatch until the signed apply is redelivered.
    fn advance_pi_marker(&self, projection: &Projection, wipe: bool) -> Result<()> {
        let generation = projection.binding.generation;
        if let Some((stored, revoked)) = self.read_pi_marker(projection)? {
            let current = stored.binding.generation;
            let mut same_gen = stored.clone();
            same_gen.binding.generation = generation;
            let exact_lineage = same_gen == *projection;
            let descriptor_rotation = generation > current
                && stored.binding.owner == projection.binding.owner
                && stored.binding.account == projection.binding.account
                && stored.binding.custody == projection.binding.custody
                && stored.binding.supply_v1 == projection.binding.supply_v1
                && projection.binding.supply_v1.credential_schema == "ordinary-api-key-v1"
                && stored.account_id == projection.account_id;
            ensure!(
                current > 0 && (exact_lineage || descriptor_rotation),
                "wrong Pi lineage"
            );
            ensure!(
                generation > current || (current == generation && (!revoked || wipe)),
                "obsolete Pi generation"
            );
            if generation == current && revoked == wipe {
                return Ok(());
            }
        }
        let base = self.auth_base.join("supply_v1");
        crate::provider_account::prepare_private_directory(&base)?;
        atomic_write(
            &self.pi_marker(projection)?,
            &serde_json::to_vec(&(projection, wipe))?,
            0o600,
        )?;
        sync_directories(&[&base, &self.auth_base])?;
        Ok(())
    }

    fn read_pi_replica(
        &self,
        expected: &Projection,
        d: &Verified,
    ) -> Result<Option<SealedProviderAuth>> {
        expected.check(d)?;
        let home = expected.binding.home(&self.auth_base)?;
        let path = home.join("replica.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(
            self.auth_base
                .join("supply_v1")
                .symlink_metadata()?
                .is_dir()
                && home.symlink_metadata()?.is_dir()
                && path.symlink_metadata()?.is_file(),
            "invalid supply home"
        );
        let e = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(
            self.verify_pi_replica(&e, d)? == *expected,
            "wrong supply projection"
        );
        Ok(Some(e))
    }
    fn apply_pi_replica(&self, e: &SealedProviderAuth) -> Result<PluginInventoryReceipt> {
        ensure!(e.projection_schema.len() <= 4096, "oversized projection");
        let hint: Projection = serde_json::from_str(&e.projection_schema)?;
        let d = builtin(&hint.binding.supply_v1.provider_key)?;
        self.apply_descriptor_replica(e, &d)
    }

    /// Apply a signed replica bound to a verified Tier 3 Custom Endpoint.
    /// Rejects unverified/unsigned envelopes, descriptor digest mismatches,
    /// SSRF/reserved destinations, and Floor violations.
    pub fn apply_custom_auth(
        &self,
        envelope: &SealedProviderAuth,
        spec: &crate::supply::descriptor::CustomEndpointSpec,
        resolver: &impl crate::supply::destination::Resolver,
    ) -> Result<PluginInventoryReceipt> {
        let d = crate::supply::descriptor::custom(spec, resolver)?;
        self.apply_descriptor_replica(envelope, &d)
    }

    pub fn apply_custom_auth_json(
        &self,
        envelope: &SealedProviderAuth,
        raw_spec: &[u8],
        resolver: &impl crate::supply::destination::Resolver,
    ) -> Result<PluginInventoryReceipt> {
        let d = crate::supply::descriptor::custom_from_json(raw_spec, resolver)?;
        self.apply_descriptor_replica(envelope, &d)
    }
    pub fn apply_descriptor_replica(
        &self,
        e: &SealedProviderAuth,
        d: &Verified,
    ) -> Result<PluginInventoryReceipt> {
        let projection = self.verify_pi_replica(e, d)?;
        let _guard = self.auth_candidates.lock();
        let previous = self.read_pi_replica(&projection, d)?;
        let payload = self.encryption.open(e)?;
        if e.action == ProviderAuthAction::Wipe {
            ensure!(payload.is_empty(), "wipe carries data");
        } else {
            serde_json::from_slice::<Enrolled>(&payload)?.validate(&projection, d)?;
            if let Some(old) = &previous {
                ensure!(
                    old.action == ProviderAuthAction::Apply
                        && self.encryption.open(old)? == payload,
                    "superseded supply generation"
                );
            }
        }
        self.advance_pi_marker(&projection, e.action == ProviderAuthAction::Wipe)?;
        let changed = previous.as_ref().is_none_or(|old| old.action != e.action);
        if changed {
            let base = self.auth_base.join("supply_v1");
            let home = projection.binding.home(&self.auth_base)?;
            for path in [&base, &home] {
                crate::provider_account::prepare_private_directory(path)?;
            }
            atomic_write(&home.join("replica.json"), &serde_json::to_vec(e)?, 0o600)?;
            sync_directories(&[&home, &base, &self.auth_base])?;
        }
        Ok(PluginInventoryReceipt {
            provider_id: e.provider_id.clone(),
            auth_generation: e.auth_generation,
            auth_generation_advanced: changed,
            runtime_changed: changed,
            replica_state: ProviderReplicaState::Current,
            materialization_state: ProviderMaterializationState::Current,
        })
    }
    /// Hold the replica lock from the final generation check through reservation.
    fn release_pi_launch(
        &self,
        expected: &Projection,
        d: &Verified,
        operation: &str,
        proof: &[u8],
    ) -> Result<Enrolled> {
        let _guard = self.auth_candidates.lock();
        self.require_current_pi(expected, false)?;
        let envelope = self
            .read_pi_replica(expected, d)?
            .context("missing supply replica")?;
        ensure!(
            envelope.action == ProviderAuthAction::Apply,
            "revoked supply"
        );
        let stored: Enrolled = serde_json::from_slice(&self.encryption.open(&envelope)?)?;
        stored.validate(expected, d)?;
        self.reserve_pi_operation(operation, proof)?;
        Ok(stored)
    }
}

impl MachinePluginStore {
    fn verify_pi_frame(&self, domain: &[u8], proof: &[u8], signature: &str) -> Result<()> {
        use crate::machine_auth::{PROVIDER_AUTH_SIGNATURE_NAMESPACE, verify_namespaced};
        let mut message = domain.to_vec();
        message.extend_from_slice(proof);
        let pin = self.auth_base.join("service.pub");
        ensure!(
            pin.symlink_metadata()?.is_file()
                && verify_namespaced(
                    &fs::read_to_string(pin)?,
                    PROVIDER_AUTH_SIGNATURE_NAMESPACE,
                    &message,
                    signature
                )?,
            "invalid supply proof"
        );
        Ok(())
    }

    /// Resolve one exact retained generation without exposing plaintext,
    /// migrating a legacy home, or touching an adjacent generation.
    pub fn lookup_pi_generation(
        &self,
        expected: &Projection,
        d: &Verified,
        purpose: Operation,
        lookup: &Lookup,
    ) -> Result<()> {
        ensure!(
            lookup.machine_key == self.encryption.public_key() && lookup.projection == *expected,
            "wrong supply lookup"
        );
        self.verify_pi_frame(
            b"matrix-pi-lookup-v1\n",
            &lookup.proof(purpose)?,
            &lookup.signature,
        )?;
        let _guard = self.auth_candidates.lock();
        self.require_current_pi(expected, matches!(purpose, Operation::Recovery))?;
        let replica = self
            .read_pi_replica(expected, d)?
            .context("missing supply generation")?;
        ensure!(
            replica.action == ProviderAuthAction::Apply,
            "revoked supply generation"
        );
        Ok(())
    }

    // A paid operation is consumed across all generations and supplies.
    // An empty or partial receipt also blocks retries after uncertain writes.
    fn reserve_pi_operation(&self, operation_id: &str, proof: &[u8]) -> Result<()> {
        ensure!(!operation_id.is_empty(), "missing operation");
        let root = self.auth_base.join("pi-operations-v1");
        crate::provider_account::prepare_private_directory(&root)?;
        let op = root.join(format!("{:x}", Sha256::digest(operation_id)));
        let mut receipt = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(op)?;
        receipt.write_all(proof)?;
        receipt.sync_all()?;
        sync_directories(&[&root, &self.auth_base])?;
        Ok(())
    }

    fn verify_pi_launch_frame(
        &self,
        d: &Verified,
        frame: PiLaunchFrame<'_>,
        input: &str,
    ) -> Result<Vec<u8>> {
        let (launch, proof, signature) = match frame {
            PiLaunchFrame::Standard(f) => (&f.launch, f.launch.proof()?, f.signature.as_str()),
            PiLaunchFrame::Pinned(f) => (&f.launch.launch, f.launch.proof()?, f.signature.as_str()),
        };
        self.verify_pi_frame(b"matrix-pi-launch-v1\n", &proof, signature)?;
        ensure!(
            launch.machine_key == self.encryption.public_key()
                && launch.input_digest == format!("{:x}", Sha256::digest(input)),
            "launch request mismatch"
        );
        launch.projection.check(d)?;
        Ok(proof)
    }

    /// Signatures cover the exact request, billing revision, serving-host pin,
    /// recipient and operation. An interrupted dispatch remains consumed across restart.
    pub async fn run_pi_inference<'a>(
        &self,
        d: &Verified,
        frame: impl Into<PiLaunchFrame<'a>>,
        input: &str,
    ) -> Result<serde_json::Value> {
        use crate::supply::{destination::HostResolver, pi::Inference};
        let frame = frame.into();
        let proof = self.verify_pi_launch_frame(d, frame, input)?;
        match frame {
            PiLaunchFrame::Standard(f) => {
                let launch = &f.launch;
                let projection = &launch.projection;
                let request = Inference {
                    descriptor: d,
                    account_id: projection.account_id.as_deref(),
                    model: &launch.remote_id,
                    input,
                };
                request
                    .send(&projection.binding.supply_v1, HostResolver, || {
                        self.release_pi_launch(projection, d, &launch.operation_id, &proof)
                    })
                    .await
            }
            PiLaunchFrame::Pinned(f) => {
                let launch = &f.launch.launch;
                let projection = &launch.projection;
                f.launch
                    .inference(d, input)
                    .send(&projection.binding.supply_v1, HostResolver, || {
                        self.release_pi_launch(projection, d, &launch.operation_id, &proof)
                    })
                    .await
            }
        }
    }

    #[cfg(all(test, feature = "test-support"))]
    async fn run_pi_inference_to_test_endpoint<'a>(
        &self,
        d: &Verified,
        frame: impl Into<PiLaunchFrame<'a>>,
        input: &str,
        test_url: url::Url,
    ) -> Result<serde_json::Value> {
        use crate::supply::pi::Inference;
        let frame = frame.into();
        let proof = self.verify_pi_launch_frame(d, frame, input)?;
        match frame {
            PiLaunchFrame::Standard(f) => {
                let launch = &f.launch;
                let projection = &launch.projection;
                let request = Inference {
                    descriptor: d,
                    account_id: projection.account_id.as_deref(),
                    model: &launch.remote_id,
                    input,
                };
                request
                    .send_to_test_endpoint(test_url, &projection.binding.supply_v1, || {
                        self.release_pi_launch(projection, d, &launch.operation_id, &proof)
                    })
                    .await
            }
            PiLaunchFrame::Pinned(f) => {
                let launch = &f.launch.launch;
                let projection = &launch.projection;
                f.launch
                    .inference(d, input)
                    .send_to_test_endpoint(test_url, &projection.binding.supply_v1, || {
                        self.release_pi_launch(projection, d, &launch.operation_id, &proof)
                    })
                    .await
            }
        }
    }
}

#[derive(Clone, Copy)]
pub enum PiLaunchFrame<'a> {
    Standard(&'a crate::supply::custody::SignedLaunch),
    Pinned(&'a crate::supply::custody::SignedPinnedLaunch),
}

impl<'a> From<&'a crate::supply::custody::SignedLaunch> for PiLaunchFrame<'a> {
    fn from(frame: &'a crate::supply::custody::SignedLaunch) -> Self {
        Self::Standard(frame)
    }
}

impl<'a> From<&'a crate::supply::custody::SignedPinnedLaunch> for PiLaunchFrame<'a> {
    fn from(frame: &'a crate::supply::custody::SignedPinnedLaunch) -> Self {
        Self::Pinned(frame)
    }
}

#[cfg(all(test, feature = "full"))]
async fn pi_fixture() -> Result<(
    tempfile::TempDir,
    MachinePluginStore,
    crate::provider_service::ProviderAuthService,
    Verified,
    Projection,
    SealedProviderAuth,
)> {
    use crate::supply::{SupplyV1, custody::Binding};
    let root = tempfile::tempdir()?;
    let machine = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into())?;
    let service =
        crate::provider_service::ProviderAuthService::open(&root.path().join("controller"))?;
    let d = builtin("cloudflare-workers-ai")?;
    let projection = Projection {
        binding: Binding {
            supply_v1: SupplyV1 {
                runtime: "pi".into(),
                provider_key: d.key().into(),
                credential_schema: "ordinary-api-key-v1".into(),
            },
            backend: "pi.openai_chat".into(),
            owner: "owner".into(),
            account: "11111111-1111-4111-8111-111111111111".into(),
            custody: "portable".into(),
            generation: 1,
        },
        descriptor_digest: d.digest().into(),
        account_id: Some("0123456789abcdef0123456789abcdef".into()),
    };
    projection.enroll(&service, &d, "fixture-token")?;
    let apply = projection.seal(&service, &d, machine.encryption_public_key(), false)?;
    machine.pin_service_key(&apply.service_public_key)?;
    machine.apply_auth(&apply).await?;
    Ok((root, machine, service, d, projection, apply))
}

#[cfg(all(test, feature = "full"))]
#[tokio::test]
async fn supply_projection_wipe_and_recovery() -> Result<()> {
    let (_root, machine, service, d, projection, apply) = pi_fixture().await?;
    let mut rotated = projection.clone();
    rotated.binding.generation += 1;
    machine.reserve_pi_operation("op", &projection.binding.frame(Operation::Launch, b"one")?)?;
    assert!(
        machine
            .reserve_pi_operation("op", &rotated.binding.frame(Operation::Launch, b"two")?)
            .is_err()
    );
    assert!(
        machine
            .reserve_pi_operation("op", &projection.binding.frame(Operation::Launch, b"one")?)
            .is_err()
    );
    let mut other = projection.clone();
    other.binding.supply_v1.provider_key = "second".into();
    assert!(
        machine
            .release_pi_launch(&other, &d, "other", b"other")
            .is_err()
    );
    for purpose in [
        Operation::Recovery,
        Operation::Retention,
        Operation::Renewal,
        Operation::Usage,
    ] {
        let lookup = Lookup::sign(
            &projection,
            &d,
            machine.encryption_public_key(),
            purpose,
            &service,
        )?;
        machine.lookup_pi_generation(&projection, &d, purpose, &lookup)?;
        assert!(
            machine
                .lookup_pi_generation(&other, &d, purpose, &lookup)
                .is_err()
        );
        let swap = if matches!(purpose, Operation::Usage) {
            Operation::Recovery
        } else {
            Operation::Usage
        };
        assert!(
            machine
                .lookup_pi_generation(&projection, &d, swap, &lookup)
                .is_err()
        );
        let mut forged = lookup.clone();
        forged.projection.binding.generation += 1;
        assert!(
            machine
                .lookup_pi_generation(&forged.projection, &d, purpose, &forged)
                .is_err()
        );
    }
    let wipe = projection.seal(&service, &d, machine.encryption_public_key(), true)?;
    let mut forged = wipe.clone();
    forged.projection_schema = serde_json::to_string(&other)?;
    assert!(machine.apply_auth(&forged).await.is_err());
    machine
        .release_pi_launch(&projection, &d, "ok", b"ok")?
        .validate(&projection, &d)?;
    machine.apply_auth(&wipe).await?;
    assert!(
        machine
            .release_pi_launch(&projection, &d, "wiped", b"wiped")
            .is_err()
    );
    assert!(machine.apply_auth(&apply).await.is_err());
    Ok(())
}

#[cfg(all(test, feature = "full"))]
#[tokio::test]
async fn supply_delayed_launch_after_rotation_and_restart() -> Result<()> {
    let (root, machine, service, d, projection, apply) = pi_fixture().await?;
    let mut rotated = projection.clone();
    rotated.binding.generation += 1;
    let db = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts")).await?;
    db.migrate().await?;
    db.execute_for_test(r#"INSERT INTO provider_account_registries VALUES ('owner',1,'{"revision":1,"accounts":[{"id":"11111111-1111-4111-8111-111111111111","provider_id":"matrix-pi","label":"test","enabled":true,"portable_credentials":true}],"defaults":{}}')"#).await?;
    let delayed = crate::supply::custody::Launch {
        projection: projection.clone(),
        agent_id: "agent".into(),
        agent_revision: 1,
        offering_id: "offering".into(),
        offering_revision: 1,
        pricing_revision: 1,
        remote_id: d.models()[0].clone(),
        machine_key: machine.encryption_public_key().into(),
        operation_id: "delayed".into(),
        input_digest: format!("{:x}", Sha256::digest(b"hello")),
    };
    let signature = service
        .account(&apply.account_id)?
        .sign_pi_launch(&db, 1, &serde_json::to_vec(&delayed)?)
        .await?;
    let recovery = Lookup::sign(
        &projection,
        &d,
        machine.encryption_public_key(),
        Operation::Recovery,
        &service,
    )?;
    rotated.enroll(&service, &d, "second-token")?;
    let fresh = rotated.seal(&service, &d, machine.encryption_public_key(), false)?;
    machine.apply_auth(&fresh).await?;
    drop(machine);
    let machine = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into())?;
    assert!(machine.apply_auth(&apply).await.is_err());
    machine.verify_pi_frame(b"matrix-pi-launch-v1\n", &delayed.proof()?, &signature)?;
    assert!(
        machine
            .release_pi_launch(
                &delayed.projection,
                &d,
                &delayed.operation_id,
                &delayed.proof()?
            )
            .is_err()
    );
    machine.lookup_pi_generation(&projection, &d, Operation::Recovery, &recovery)?;
    machine
        .release_pi_launch(&rotated, &d, "fresh", b"new")?
        .validate(&rotated, &d)?;
    Ok(())
}

#[cfg(all(test, feature = "full", feature = "test-support"))]
async fn serve_pinned_openrouter_once(
    listener: tokio::net::TcpListener,
    expected_model: &str,
) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut socket, _) = listener.accept().await?;
    let mut buf = vec![0u8; 8192];
    let mut total = 0usize;
    let header_end = loop {
        let n = socket.read(&mut buf[total..]).await?;
        ensure!(n > 0, "unexpected EOF");
        total += n;
        if let Some(pos) = buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = std::str::from_utf8(&buf[..header_end])?;
    assert!(
        headers
            .to_ascii_lowercase()
            .contains("authorization: bearer or-wire-token")
    );
    let content_len: usize = headers
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())?
        })
        .unwrap_or(0);
    while total < header_end + content_len {
        let n = socket.read(&mut buf[total..]).await?;
        ensure!(n > 0, "truncated body");
        total += n;
    }
    let body: serde_json::Value =
        serde_json::from_slice(&buf[header_end..header_end + content_len])?;
    assert_eq!(body["model"], serde_json::json!(expected_model));
    assert_eq!(body["provider"]["only"], serde_json::json!(["fireworks"]));
    assert_eq!(body["provider"]["order"], serde_json::json!(["fireworks"]));
    assert_eq!(
        body["provider"]["allow_fallbacks"],
        serde_json::json!(false)
    );
    assert_eq!(body["provider"]["zdr"], serde_json::json!(true));
    assert_eq!(
        body["provider"]["data_collection"],
        serde_json::json!("deny")
    );
    let reply = r#"{"id":"cmpl-1","choices":[]}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        reply.len(),
        reply
    );
    socket.write_all(response.as_bytes()).await?;
    Ok(())
}

#[cfg(all(test, feature = "full", feature = "test-support"))]
#[tokio::test]
async fn supply_pinned_launch_dispatches_discovered_openrouter_model_and_host_zdr_pins_over_http()
-> Result<()> {
    use crate::supply::{
        SupplyV1,
        custody::{Binding, Launch, PinnedLaunch, SignedPinnedLaunch},
        pi::ServingHostPin,
    };

    let root = tempfile::tempdir()?;
    let machine = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into())?;
    let service =
        crate::provider_service::ProviderAuthService::open(&root.path().join("controller"))?;
    let d = builtin("openrouter")?;
    let account = "33333333-3333-4333-8333-333333333333";
    let projection = Projection {
        binding: Binding {
            supply_v1: SupplyV1 {
                runtime: "pi".into(),
                provider_key: d.key().into(),
                credential_schema: "ordinary-api-key-v1".into(),
            },
            backend: "pi.openai_chat".into(),
            owner: "owner".into(),
            account: account.into(),
            custody: "portable".into(),
            generation: 1,
        },
        descriptor_digest: d.digest().into(),
        account_id: None,
    };
    projection.enroll(&service, &d, "or-wire-token")?;
    let apply = projection.seal(&service, &d, machine.encryption_public_key(), false)?;
    machine.pin_service_key(&apply.service_public_key)?;
    machine.apply_auth(&apply).await?;

    let db = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts")).await?;
    db.migrate().await?;
    db.execute_for_test(&format!(
        r#"INSERT INTO provider_account_registries VALUES ('owner',1,'{{"revision":1,"accounts":[{{"id":"{account}","provider_id":"matrix-pi","label":"or","enabled":true,"portable_credentials":true}}],"defaults":{{}}}}')"#
    ))
    .await?;

    // Discovered model NOT in openrouter.json static list, with Serving Host + ZDR pin.
    let remote_id = "x-ai/grok-4-discovered";
    assert!(!d.models().iter().any(|m| m == remote_id));
    let prompt = "Summarize safely even when prompt mentions sk-ant-example";
    let pinned = PinnedLaunch {
        launch: Launch {
            projection,
            agent_id: "agt-or".into(),
            agent_revision: 1,
            offering_id: "off-discovered-1".into(),
            offering_revision: 2,
            pricing_revision: 1,
            remote_id: remote_id.into(),
            machine_key: machine.encryption_public_key().into(),
            operation_id: "op-wire-pinned-1".into(),
            input_digest: format!("{:x}", Sha256::digest(prompt)),
        },
        offering_data_policy: "zdr".into(),
        supported_serving_hosts: vec!["fireworks".into(), "together".into()],
        serving_host_pin: Some(ServingHostPin {
            pinned_hosts: vec!["fireworks".into()],
            allow_fallbacks: false,
            require_zdr: true,
            data_collection_deny: true,
        }),
    };
    let signature = service
        .account(&apply.account_id)?
        .sign_pi_launch(&db, 1, &serde_json::to_vec(&pinned)?)
        .await?;
    let signed = SignedPinnedLaunch {
        launch: pinned,
        signature,
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let test_url = url::Url::parse(&format!("http://{addr}/api/v1/chat/completions"))?;
    let (srv_res, cli_res) = tokio::join!(
        serve_pinned_openrouter_once(listener, remote_id),
        machine.run_pi_inference_to_test_endpoint(&d, &signed, prompt, test_url.clone())
    );
    srv_res?;
    assert_eq!(cli_res?["id"], serde_json::json!("cmpl-1"));
    assert!(
        machine
            .run_pi_inference_to_test_endpoint(&d, &signed, prompt, test_url)
            .await
            .is_err()
    );
    Ok(())
}

#[cfg(all(test, feature = "full"))]
fn test_custom_spec(
    key: &str,
    revision: u64,
    label: &str,
    url: &str,
    models: &[&str],
) -> crate::supply::descriptor::CustomEndpointSpec {
    use crate::supply::descriptor::{Auth, CustomEndpointSpec, Protocol};
    CustomEndpointSpec {
        provider_key: key.into(),
        revision,
        label: label.into(),
        base_url: url.into(),
        protocol: Protocol::OpenaiChat,
        auth: Auth::Bearer,
        models: models.iter().map(|m| (*m).into()).collect(),
    }
}

#[cfg(all(test, feature = "full"))]
fn test_custom_proj(d: &Verified, account: &str, generation: u64) -> Projection {
    use crate::supply::{SupplyV1, custody::Binding};
    Projection {
        binding: Binding {
            supply_v1: SupplyV1 {
                runtime: "pi".into(),
                provider_key: d.key().into(),
                credential_schema: "ordinary-api-key-v1".into(),
            },
            backend: "pi.openai_chat".into(),
            owner: "owner".into(),
            account: account.into(),
            custody: "portable".into(),
            generation,
        },
        descriptor_digest: d.digest().into(),
        account_id: None,
    }
}

#[cfg(all(test, feature = "full"))]
fn apply_custom_rev(
    machine: &MachinePluginStore,
    service: &crate::provider_service::ProviderAuthService,
    spec: &crate::supply::descriptor::CustomEndpointSpec,
    account: &str,
    auth: (u64, &str, bool),
    resolver: &impl crate::supply::destination::Resolver,
) -> Result<(Verified, Projection)> {
    let (generation, token, confirmed) = auth;
    let d = crate::supply::descriptor::custom(spec, resolver)?;
    let p = test_custom_proj(&d, account, generation);
    p.sync_custom_vault(service, &d, token, confirmed)?;
    let env = p.seal(service, &d, machine.encryption_public_key(), false)?;
    if generation == 1 {
        machine.pin_service_key(&env.service_public_key)?;
    }
    machine.apply_custom_auth(&env, spec, resolver)?;
    Ok((d, p))
}

#[cfg(all(test, feature = "full"))]
struct TestPublicDns;
#[cfg(all(test, feature = "full"))]
impl crate::supply::destination::Resolver for TestPublicDns {
    fn resolve(&self, _host: &str) -> Result<crate::supply::destination::Resolution> {
        Ok(crate::supply::destination::Resolution {
            aliases: Vec::new(),
            addresses: vec!["93.184.216.34".parse()?],
        })
    }
}

#[cfg(all(test, feature = "full"))]
#[tokio::test]
async fn supply_custom_endpoint_apply_and_rotation_same_origin_and_origin_change() -> Result<()> {
    use crate::supply::descriptor::custom;
    let root = tempfile::tempdir()?;
    let machine = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into())?;
    let service =
        crate::provider_service::ProviderAuthService::open(&root.path().join("controller"))?;
    let acct = "44444444-4444-4444-8444-444444444444";

    let spec_v1 = test_custom_spec(
        "custom-edge",
        1,
        "Edge v1",
        "https://one.example.org/v1/chat/completions",
        &["edge-1"],
    );
    let (d1, p1) = apply_custom_rev(
        &machine,
        &service,
        &spec_v1,
        acct,
        (1, "edge-tok-1", false),
        &TestPublicDns,
    )?;
    let env1 = p1.seal(&service, &d1, machine.encryption_public_key(), false)?;
    for (lbl, url) in [
        ("Edge v1", "https://127.0.0.1/v1/chat/completions"),
        ("Edge v1", "https://api.anthropic.com/v1/messages"),
        ("Tampered", "https://one.example.org/v1/chat/completions"),
    ] {
        let bad = test_custom_spec("custom-edge", 1, lbl, url, &["edge-1"]);
        assert!(
            machine
                .apply_custom_auth(&env1, &bad, &TestPublicDns)
                .is_err()
        );
    }
    machine
        .release_pi_launch(&p1, &d1, "custom-op-1", b"proof-1")?
        .validate(&p1, &d1)?;

    // Same-origin rotation to rev 2 (gen 2).
    let spec_v2 = test_custom_spec(
        "custom-edge",
        2,
        "Edge v2",
        "https://one.example.org/v2/chat/completions",
        &["edge-1", "edge-2"],
    );
    let (d2, p2) = apply_custom_rev(
        &machine,
        &service,
        &spec_v2,
        acct,
        (2, "edge-tok-2", false),
        &TestPublicDns,
    )?;
    assert!(
        machine
            .release_pi_launch(&p1, &d1, "stale-1", b"p")
            .is_err()
    );
    machine
        .release_pi_launch(&p2, &d2, "custom-op-2", b"proof-2")?
        .validate(&p2, &d2)?;

    // Origin-change rotation to rev 3 (gen 3, confirmed).
    let spec_v3 = test_custom_spec(
        "custom-edge",
        3,
        "Edge v3",
        "https://two.example.org/v1/chat/completions",
        &["edge-3"],
    );
    let (d3, p3) = apply_custom_rev(
        &machine,
        &service,
        &spec_v3,
        acct,
        (3, "edge-tok-3", true),
        &TestPublicDns,
    )?;
    assert!(
        machine
            .release_pi_launch(&p2, &d2, "stale-2", b"p")
            .is_err()
    );
    machine
        .release_pi_launch(&p3, &d3, "custom-op-3", b"proof-3")?
        .validate(&p3, &d3)?;

    // Cross-provider swap at gen 4 is refused as wrong Pi lineage.
    let df = custom(
        &test_custom_spec(
            "custom-other",
            1,
            "Other",
            "https://three.example.org/v1/chat/completions",
            &["other-1"],
        ),
        &TestPublicDns,
    )?;
    assert!(
        machine
            .advance_pi_marker(&test_custom_proj(&df, acct, 4), false)
            .is_err()
    );
    Ok(())
}

#[cfg(all(test, feature = "full"))]
#[tokio::test]
async fn supply_custom_endpoint_higher_gen_wipe_revokes_offline_machine() -> Result<()> {
    use crate::supply::descriptor::custom;
    let root = tempfile::tempdir()?;
    let machine = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into())?;
    let service =
        crate::provider_service::ProviderAuthService::open(&root.path().join("controller"))?;
    let acct = "55555555-5555-4555-8555-555555555555";

    // Apply gen 1 / d1 on Machine; confirm gen 1 launch release works.
    let spec_v1 = test_custom_spec(
        "custom-offline",
        1,
        "Offline v1",
        "https://one.example.org/v1/chat/completions",
        &["m-1"],
    );
    let (d1, p1) = apply_custom_rev(
        &machine,
        &service,
        &spec_v1,
        acct,
        (1, "tok-1", false),
        &TestPublicDns,
    )?;
    machine
        .release_pi_launch(&p1, &d1, "op-before-wipe", b"p1")?
        .validate(&p1, &d1)?;

    // Rotate vault to gen 2 / d2 WITHOUT delivering gen 2 Apply to the offline Machine.
    let spec_v2 = test_custom_spec(
        "custom-offline",
        2,
        "Offline v2",
        "https://two.example.org/v1/chat/completions",
        &["m-2"],
    );
    let d2 = custom(&spec_v2, &TestPublicDns)?;
    let p2 = test_custom_proj(&d2, acct, 2);
    p2.sync_custom_vault(&service, &d2, "tok-2", true)?;

    // Deliver gen 2 Wipe directly to the Machine that missed gen 2 Apply.
    let wipe2 = p2.seal(&service, &d2, machine.encryption_public_key(), true)?;
    machine.apply_custom_auth(&wipe2, &spec_v2, &TestPublicDns)?;

    // Gen 1 and gen 2 releases are both refused now; same-gen mismatched Wipe is also refused.
    assert!(
        machine
            .release_pi_launch(&p1, &d1, "op-after-wipe-1", b"p1")
            .is_err()
    );
    assert!(
        machine
            .release_pi_launch(&p2, &d2, "op-after-wipe-2", b"p2")
            .is_err()
    );
    let mut wrong_same_gen = p1;
    wrong_same_gen.binding.generation = 2;
    assert!(machine.advance_pi_marker(&wrong_same_gen, true).is_err());
    Ok(())
}
