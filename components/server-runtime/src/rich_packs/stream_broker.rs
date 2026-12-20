//! One bounded, ephemeral buffer per K3 grant. The writer is shared by
//! reference so a matching tuple from a different Home cannot validate it.
use anyhow::{Result, ensure};
use parking_lot::Mutex;

use crate::actor_ledger::{HomeWriter, LocalCas, ObjectRef, ResourceBinding};

pub struct StreamBroker<'a> {
    home: &'a Mutex<HomeWriter>,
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
        Ok(Self {
            home,
            grant,
            max_bytes,
            bytes: Vec::new(),
        })
    }

    pub fn binding(&self) -> ResourceBinding {
        self.grant.clone()
    }

    fn validate(&self, writer: &HomeWriter, binding: &ResourceBinding) -> Result<()> {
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
        writer.validate_binding(binding)
    }

    pub fn renew(&mut self, binding: &ResourceBinding, expiry: i64) -> Result<ResourceBinding> {
        let mut writer = self.home.lock();
        self.validate(&writer, binding)?;
        self.grant = writer.renew(binding, expiry)?;
        Ok(self.binding())
    }

    pub fn append(&mut self, binding: &ResourceBinding, chunk: &[u8]) -> Result<()> {
        let writer = self.home.lock();
        self.validate(&writer, binding)?;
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
        self.validate(&self.home.lock(), binding)?;
        Ok(&self.bytes)
    }

    pub fn close(&self, binding: &ResourceBinding) -> Result<()> {
        let mut writer = self.home.lock();
        self.validate(&writer, binding)?;
        ensure!(writer.revoke(binding)?, "stream already closed");
        Ok(())
    }

    /// Trusted teardown can outlive expiry. Never substitute a fresh lookup.
    pub fn cleanup(&self) -> Result<bool> {
        self.home.lock().revoke(&self.grant)
    }

    /// Do not hold the writer over fsync. Recheck and seal before handing
    /// off the pin. A lease lost during publication leaves only a CAS orphan.
    pub fn finalize_to_cas(&self, cas: &LocalCas, binding: &ResourceBinding) -> Result<ObjectRef> {
        let object = cas.stage(self.read(binding)?)?;
        self.close(binding)?;
        Ok(object)
    }
}
