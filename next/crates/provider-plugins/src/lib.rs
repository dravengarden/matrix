//! One registry per Machine. The host owns policy, inventory and session lifetime.
//! Selection never writes to a worker or grants account admission.
mod login;
mod package;
mod seal;
pub use login::*;
use machine_wire::{PluginInstallationState, PluginInventory, PluginKind};
pub use package::{Package, Policy};
pub use seal::{Sealing, seal};
use std::collections::BTreeMap;

pub type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub struct Registry {
    installed: BTreeMap<String, Package>,
    active: BTreeMap<String, String>,
    sessions: BTreeMap<String, Pin>,
}

struct Pin {
    digest: String,
    attempt: Option<String>,
}

impl Registry {
    /// Register an observed installation. Only a checked candidate can become current.
    pub fn install(&mut self, package: Package, observed: &PluginInventory) -> Result<()> {
        let r = &package.desired.release;
        if observed.state != PluginInstallationState::Active
            || observed.plugin_kind != PluginKind::AgentProvider
            || observed.plugin_id != r.plugin_id
            || observed.plugin_version != r.plugin_version
            || observed.generation_digest != r.artifact_digest
            || observed.contract_fingerprint != r.contract_fingerprint
        {
            return Err("inventory: expected active matching generation");
        }
        if let Some(old) = self.installed.get(&r.artifact_digest) {
            if old.identity != package.identity {
                return Err("digest: different wrapper already installed");
            }
        } else if self.installed.len() >= 128 {
            return Err("installation limit");
        }
        self.active
            .insert(r.plugin_id.clone(), r.artifact_digest.clone());
        self.installed.insert(r.artifact_digest.clone(), package);
        Ok(())
    }
    pub fn current(&self, id: &str) -> Option<&Package> {
        self.installed.get(self.active.get(id)?)
    }
    /// A caller restoring its ledger must reestablish pins before allowing retirement.
    pub fn restore(&mut self, session: &str, digest: &str, attempt: Option<String>) -> Result<()> {
        if !self.installed.contains_key(digest)
            || self.sessions.contains_key(session)
            || attempt
                .as_ref()
                .is_some_and(|a| a.is_empty() || a.len() > 256)
            || session.is_empty()
            || session.len() > 256
            || self.sessions.len() >= 4096
        {
            return Err("session: invalid or duplicate pin");
        }
        self.sessions.insert(
            session.into(),
            Pin {
                digest: digest.into(),
                attempt,
            },
        );
        Ok(())
    }
    /// If the idle digest differs, wait for hibernation of that exact worker.
    /// Keep the pin on uncertain delivery until the host resolves the turn.
    pub fn begin(&mut self, session: &str, id: &str, attempt: &str) -> Result<Start<'_>> {
        if attempt.is_empty()
            || attempt.len() > 256
            || !self.current(id).is_some_and(|p| p.allows("start_worker"))
        {
            return Err("start not granted");
        }
        let digest = self.active.get(id).ok_or("no current generation")?.clone();
        if let Some(pin) = self.sessions.get_mut(session) {
            if pin.attempt.is_some() {
                return Err("session already running");
            }
            if self.installed[&pin.digest].manifest.id != id {
                return Err("session bound to another plugin");
            }
            if pin.digest != digest {
                return Ok(Start::Hibernate(pin.digest.clone()));
            }
            pin.attempt = Some(attempt.into());
        } else {
            self.restore(session, &digest, Some(attempt.into()))?;
        }
        Ok(Start::Ready(&self.installed[&digest]))
    }
    pub fn finished(&mut self, session: &str, digest: &str, attempt: &str) -> Result<()> {
        let pin = self
            .sessions
            .get_mut(session)
            .filter(|p| p.attempt.as_deref() == Some(attempt) && p.digest == digest)
            .ok_or("turn: no matching pin")?;
        pin.attempt = None;
        Ok(())
    }
    pub fn detached(&mut self, session: &str, digest: &str) -> Result<()> {
        if !self
            .sessions
            .get(session)
            .is_some_and(|p| p.attempt.is_none() && p.digest == digest)
        {
            return Err("session: expected matching idle pin");
        }
        self.sessions.remove(session);
        Ok(())
    }
    pub fn retire(&mut self, digest: &str) -> Result<()> {
        if self.sessions.values().any(|p| p.digest == digest) {
            return Err("generation in use");
        }
        let package = self.installed.remove(digest).ok_or("unknown generation")?;
        let id = &package.manifest.id;
        if self.active.get(id).is_some_and(|d| d == digest) {
            self.active.remove(id);
        }
        Ok(())
    }
}

pub enum Start<'a> {
    Hibernate(String),
    Ready(&'a Package),
}

#[cfg(test)]
mod tests;
