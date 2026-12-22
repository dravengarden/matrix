//! One bounded, ephemeral buffer per K3 grant, tied to the issuing Home.
use anyhow::{Result, ensure};
use parking_lot::Mutex;

use crate::actor_ledger::{HomeWriter, LedgerReads, LocalCas, ObjectRef, ResourceBinding};
use crate::actor_runtime::ActorRuntimeHost;

/// Trusted adapter to the sole Home writer. Cleanup is generation-fenced
/// even when the lease has expired. Live use must pass validation first.
pub trait ResourceAuthority: Send + Sync {
    fn validate_binding(&self, binding: &ResourceBinding) -> Result<()>;
    fn renew(&self, binding: &ResourceBinding, expiry: i64) -> Result<ResourceBinding>;
    fn revoke(&self, binding: &ResourceBinding) -> Result<bool>;
}

impl ResourceAuthority for Mutex<HomeWriter> {
    fn validate_binding(&self, binding: &ResourceBinding) -> Result<()> {
        self.lock().validate_binding(binding)
    }
    fn renew(&self, binding: &ResourceBinding, expiry: i64) -> Result<ResourceBinding> {
        self.lock().renew(binding, expiry)
    }
    fn revoke(&self, binding: &ResourceBinding) -> Result<bool> {
        self.lock().revoke(binding)
    }
}

impl<B: Send + Sync, E: Send + Sync> ResourceAuthority for ActorRuntimeHost<B, E> {
    fn validate_binding(&self, binding: &ResourceBinding) -> Result<()> {
        ActorRuntimeHost::validate_binding(self, binding)
    }
    fn renew(&self, binding: &ResourceBinding, expiry: i64) -> Result<ResourceBinding> {
        ActorRuntimeHost::renew(self, binding, expiry)
    }
    fn revoke(&self, binding: &ResourceBinding) -> Result<bool> {
        ActorRuntimeHost::revoke(self, binding)
    }
}

pub struct StreamBroker<'a> {
    home: &'a dyn ResourceAuthority,
    grant: ResourceBinding,
    max_bytes: usize,
    bytes: Vec<u8>,
}

impl<'a> StreamBroker<'a> {
    /// Trusted ingress supplies the authenticated actor and scope.
    pub fn bind(
        home: &'a Mutex<HomeWriter>,
        epoch: i64,
        stream: &str,
        scope: &str,
        actor: &str,
        expires_at_ms: i64,
        max_bytes: usize,
    ) -> Result<Self> {
        ensure!(
            max_bytes > 0 && [stream, scope, actor].iter().all(|s| !s.trim().is_empty()),
            "invalid stream"
        );
        let grant = home.lock().bind_at(
            epoch,
            stream,
            scope,
            actor,
            expires_at_ms,
            chrono::Utc::now().timestamp_millis(),
        )?;
        Self::adopt(home, grant, max_bytes)
    }

    /// Adopt the grant returned by host.resource after the Pack's K1 turn.
    /// Never mint a replacement binding on a retry or failed adoption.
    pub fn adopt(
        home: &'a dyn ResourceAuthority,
        grant: ResourceBinding,
        max_bytes: usize,
    ) -> Result<Self> {
        ensure!(max_bytes > 0, "invalid stream capacity");
        let broker = Self {
            home,
            grant,
            max_bytes,
            bytes: Vec::new(),
        };
        broker.validate(&broker.grant)?;
        Ok(broker)
    }

    pub fn binding(&self) -> ResourceBinding {
        self.grant.clone()
    }

    fn validate(&self, binding: &ResourceBinding) -> Result<()> {
        let grant = &self.grant;
        ensure!(
            binding.object_ref == grant.object_ref
                && binding.owner_actor == grant.owner_actor
                && binding.scope_ref == grant.scope_ref
                && binding.generation == grant.generation
                && binding.home_epoch == grant.home_epoch
                && binding.expires_at_ms == grant.expires_at_ms
                && binding.expires_at_ms > chrono::Utc::now().timestamp_millis(),
            "foreign or stale stream lease"
        );
        self.home.validate_binding(binding)
    }

    pub fn renew(&mut self, binding: &ResourceBinding, expiry: i64) -> Result<ResourceBinding> {
        self.validate(binding)?;
        self.grant = self.home.renew(binding, expiry)?;
        Ok(self.binding())
    }

    pub fn append(&mut self, binding: &ResourceBinding, chunk: &[u8]) -> Result<()> {
        self.validate(binding)?;
        ensure!(
            chunk.len() <= self.max_bytes - self.bytes.len(),
            "stream full"
        );
        let needed = self.bytes.len() + chunk.len();
        if needed > self.bytes.capacity() {
            let target = self
                .bytes
                .capacity()
                .saturating_mul(2)
                .max(needed)
                .min(self.max_bytes);
            self.bytes.try_reserve_exact(target - self.bytes.len())?;
        }
        self.bytes.extend_from_slice(chunk);
        Ok(())
    }

    pub fn read(&self, binding: &ResourceBinding) -> Result<&[u8]> {
        self.validate(binding)?;
        Ok(&self.bytes)
    }

    pub fn close(&self, binding: &ResourceBinding) -> Result<()> {
        self.validate(binding)?;
        ensure!(self.home.revoke(binding)?, "stream already closed");
        Ok(())
    }

    /// Trusted teardown can outlive expiry. Never substitute a fresh lookup.
    pub fn cleanup(&self) -> Result<bool> {
        self.home.revoke(&self.grant)
    }

    /// Do not hold the writer over fsync. Recheck and seal before handing
    /// off the pin. A lease lost during publication leaves only a CAS orphan.
    pub fn finalize_to_cas(&self, cas: &LocalCas, binding: &ResourceBinding) -> Result<ObjectRef> {
        let object = cas.stage(self.read(binding)?)?;
        self.close(binding)?;
        Ok(object)
    }
}
