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

    fn pi_current(&self, expected: &Projection) -> Result<Option<(u64, bool)>> {
        let path = self.pi_marker(expected)?;
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(path.symlink_metadata()?.is_file(), "invalid Pi marker");
        let (mut stored, revoked): (Projection, bool) = serde_json::from_slice(&fs::read(path)?)?;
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
        if let Some((current, revoked)) = self.pi_current(projection)? {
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

    /// Signatures cover the exact request, billing revision, recipient and
    /// operation. An interrupted dispatch remains consumed across restart.
    pub async fn run_pi_inference(
        &self,
        d: &Verified,
        frame: &crate::supply::custody::SignedLaunch,
        input: &str,
    ) -> Result<serde_json::Value> {
        use crate::supply::{destination::HostResolver, pi::Inference};
        let launch = &frame.launch;
        let projection = &launch.projection;
        self.verify_pi_frame(b"matrix-pi-launch-v1\n", &launch.proof()?, &frame.signature)?;
        ensure!(
            launch.machine_key == self.encryption.public_key()
                && launch.input_digest == format!("{:x}", Sha256::digest(input)),
            "launch request mismatch"
        );
        projection.check(d)?;
        let request = Inference {
            descriptor: d,
            account_id: projection.account_id.as_deref(),
            model: &launch.remote_id,
            input,
        };
        request
            .send(&projection.binding.supply_v1, HostResolver, || {
                self.release_pi_launch(projection, d, &launch.operation_id, &launch.proof()?)
            })
            .await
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
