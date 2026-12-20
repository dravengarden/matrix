//! Validate resource requests under the Home lock. K1 records the whole
//! request in the log. K3 grants live leases only after a successful K1.
//! Opening a new epoch expires every grant, so replay must never rebind.
use std::collections::BTreeSet;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ActorRuntimeHost, Home, envelope::amount};
use crate::actor_ledger::{HomeWriter, ResourceBinding};

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum ResourceChange {
    Bind {
        binding: ResourceRequest,
    },
    Release {
        resource_id: String,
        binding_key: String,
        generation: i64,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ResourceRequest {
    binding_key: String,
    resource_id: String,
    kind: String,
    metadata: Value,
    expires_at_ms: i64,
}

fn lookup(writer: &HomeWriter, id: &str) -> Result<Option<ResourceBinding>> {
    writer.checkpoints().with_reader(|db| {
        let mut stmt = db.prepare(
            "SELECT scope_ref,owner_actor,generation,expires_at_ms,epoch FROM bindings CROSS JOIN home
             WHERE object_ref=? AND released=0")?;
        let mut rows = stmt.query([id])?;
        let Some(row) = rows.next()? else {return Ok(None)};
        Ok(Some(ResourceBinding {
            object_ref:id.into(),scope_ref:row.get(0)?,owner_actor:row.get(1)?,
            generation:row.get(2)?,expires_at_ms:row.get(3)?,home_epoch:row.get(4)?,
        }))
    })
}

pub(super) fn validate(
    writer: &HomeWriter,
    actor: &str,
    changes: &[ResourceChange],
    admitted_now: i64,
) -> Result<()> {
    let mut objects = BTreeSet::new();
    let mut scopes = BTreeSet::new();
    for change in changes {
        let (object, scope) = match change {
            ResourceChange::Bind { binding: b } => {
                amount(b.expires_at_ms)?;
                ensure!(
                    !b.kind.trim().is_empty() && b.expires_at_ms > admitted_now,
                    "invalid resource request"
                );
                ensure!(
                    lookup(writer, &b.resource_id)?
                        .is_none_or(|old| old.expires_at_ms <= admitted_now),
                    "resource in use"
                );
                (&b.resource_id, &b.binding_key)
            }
            ResourceChange::Release {
                resource_id,
                binding_key,
                generation,
            } => {
                amount(*generation)?;
                ensure!(
                    lookup(writer, resource_id)?.is_some_and(|old| old.owner_actor == actor
                        && old.scope_ref == *binding_key
                        && old.generation == *generation),
                    "stale or foreign resource"
                );
                (resource_id, binding_key)
            }
        };
        ensure!(
            !object.trim().is_empty()
                && !scope.trim().is_empty()
                && objects.insert(object)
                && scopes.insert(scope),
            "missing or duplicate resource identity"
        );
    }
    Ok(())
}

impl Home {
    pub(super) fn activate(
        &mut self,
        actor: &str,
        epoch: i64,
        changes: &[ResourceChange],
        admitted_now: i64,
    ) -> Result<()> {
        // A storage error after K1 must not expose a partially installed
        // lease set. Fence use until reopening the Home invalidates it.
        self.resources_fenced = true;
        for change in changes {
            match change {
                ResourceChange::Bind { binding: b } => {
                    self.writer.bind_at(
                        epoch,
                        &b.resource_id,
                        &b.binding_key,
                        actor,
                        b.expires_at_ms,
                        admitted_now,
                    )?;
                }
                ResourceChange::Release {
                    resource_id,
                    binding_key,
                    generation,
                } => {
                    ensure!(
                        self.writer.revoke(&ResourceBinding {
                            owner_actor: actor.into(),
                            object_ref: resource_id.clone(),
                            scope_ref: binding_key.clone(),
                            generation: *generation,
                            home_epoch: epoch,
                            expires_at_ms: 0
                        })?,
                        "stale resource release"
                    );
                }
            }
        }
        self.resources_fenced = false;
        Ok(())
    }
}

impl<B, E> ActorRuntimeHost<B, E> {
    /// Trusted Provider use only. Validate again before each use or renewal.
    pub fn resource(&self, actor: &str, scope: &str, id: &str) -> Result<ResourceBinding> {
        let home = self.home.lock();
        ensure!(!home.resources_fenced, "reopen Home after K3 failure");
        let binding =
            lookup(&home.writer, id)?.ok_or_else(|| anyhow::anyhow!("missing resource"))?;
        ensure!(
            binding.owner_actor == actor && binding.scope_ref == scope,
            "foreign resource"
        );
        home.writer.validate_binding(&binding)?;
        Ok(binding)
    }

    pub fn validate_binding(&self, binding: &ResourceBinding) -> Result<()> {
        let home = self.home.lock();
        ensure!(!home.resources_fenced, "reopen Home after K3 failure");
        home.writer.validate_binding(binding)
    }

    pub fn renew(&self, binding: &ResourceBinding, expiry: i64) -> Result<ResourceBinding> {
        amount(expiry)?;
        let mut home = self.home.lock();
        ensure!(!home.resources_fenced, "reopen Home after K3 failure");
        home.writer.renew(binding, expiry)
    }

    pub fn revoke(&self, binding: &ResourceBinding) -> Result<bool> {
        self.home.lock().writer.revoke(binding)
    }
}
