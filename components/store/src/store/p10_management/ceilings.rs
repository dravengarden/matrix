//! Durable authoritative ceiling resolution for P10 Portolan B profiles
//! (`req-v2a108`).
//!
//! Resolves the three authoritative bounds (`[host, owner, user]`) and their
//! monotonic revisions from durable database state so neither HTTP nor MCP
//! callers can supply or inflate ceilings.

use super::types::{P10AuthoritativeCeilings, valid_id};
use crate::store::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const PLATFORM_MAX_DEPTH: u64 = 8;
const PLATFORM_MAX_DESIGN_ROUNDS: u64 = 6;
const PLATFORM_MAX_IMPL_ROUNDS: u64 = 6;
const PLATFORM_MAX_AGE_SECONDS: u64 = 3_600;
const PLATFORM_MAX_CPU_MILLIS: u64 = 64_000;
const PLATFORM_MAX_MEMORY_MIB: u64 = 262_144;
const PLATFORM_MAX_SLOTS: u64 = 64;

fn parse_u64_cap(
    caps: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<Option<u64>> {
    match caps.get(key) {
        None => Ok(None),
        Some(v) => match v.as_u64() {
            Some(n) => Ok(Some(n)),
            None => bail!("ceiling_unavailable"),
        },
    }
}

struct UserCeilingCaps {
    user_revision: u64,
    max_depth: u64,
    design_rounds: u64,
    implementation_rounds: u64,
    max_age_seconds: u64,
    max_cpu_millis: u64,
    max_memory_mib: u64,
    max_slots: u64,
}

fn parse_user_ceiling_caps(prefs: &[(String, String)]) -> Result<UserCeilingCaps> {
    let mut user_revision = 0_u64;
    let mut max_depth = PLATFORM_MAX_DEPTH;
    let mut design_rounds = PLATFORM_MAX_DESIGN_ROUNDS;
    let mut implementation_rounds = PLATFORM_MAX_IMPL_ROUNDS;
    let mut max_age_seconds = PLATFORM_MAX_AGE_SECONDS;
    let mut max_cpu_millis = PLATFORM_MAX_CPU_MILLIS;
    let mut max_memory_mib = PLATFORM_MAX_MEMORY_MIB;
    let mut max_slots = PLATFORM_MAX_SLOTS;

    for (scope, raw) in prefs {
        if scope == "p10_ceilings" {
            let val: serde_json::Value = match serde_json::from_str(raw) {
                Ok(v) => v,
                Err(error) => {
                    tracing::warn!(%error, "malformed p10_ceilings user preference");
                    bail!("ceiling_unavailable");
                }
            };
            let Some(root) = val.as_object() else {
                bail!("ceiling_unavailable");
            };
            let rev = match root.get("revision") {
                None => 1_u64,
                Some(v) => match v.as_u64() {
                    Some(n) => n,
                    None => bail!("ceiling_unavailable"),
                },
            };
            user_revision = user_revision.saturating_add(rev);
            let caps = match root.get("values") {
                Some(v) => match v.as_object() {
                    Some(obj) => obj,
                    None => bail!("ceiling_unavailable"),
                },
                None => root,
            };
            if let Some(v) = parse_u64_cap(caps, "max_depth")? {
                max_depth = max_depth.min(v);
            }
            if let Some(v) = parse_u64_cap(caps, "design_rounds")? {
                design_rounds = design_rounds.min(v);
            }
            if let Some(v) = parse_u64_cap(caps, "implementation_rounds")? {
                implementation_rounds = implementation_rounds.min(v);
            }
            if let Some(v) = parse_u64_cap(caps, "max_age_seconds")? {
                max_age_seconds = max_age_seconds.min(v);
            }
            if let Some(v) = parse_u64_cap(caps, "max_cpu_millis")? {
                max_cpu_millis = max_cpu_millis.min(v);
            }
            if let Some(v) = parse_u64_cap(caps, "max_memory_mib")? {
                max_memory_mib = max_memory_mib.min(v);
            }
            if let Some(v) = parse_u64_cap(caps, "max_slots")? {
                max_slots = max_slots.min(v);
            }
        }
    }
    Ok(UserCeilingCaps {
        user_revision,
        max_depth,
        design_rounds,
        implementation_rounds,
        max_age_seconds,
        max_cpu_millis,
        max_memory_mib,
        max_slots,
    })
}

type StableMachineRow = (String, String, String, String, String);

fn derive_stable_host_revision(machines: &[StableMachineRow]) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(b"p10-host-ceiling-v1\0");
    for cap in [
        PLATFORM_MAX_DEPTH,
        PLATFORM_MAX_DESIGN_ROUNDS,
        PLATFORM_MAX_IMPL_ROUNDS,
        PLATFORM_MAX_AGE_SECONDS,
        PLATFORM_MAX_CPU_MILLIS,
        PLATFORM_MAX_MEMORY_MIB,
        PLATFORM_MAX_SLOTS,
    ] {
        hasher.update(cap.to_be_bytes());
    }
    for (id, public_key, platform, arch, mode) in machines {
        for field in [id, public_key, platform, arch, mode] {
            hasher.update((field.len() as u64).to_be_bytes());
            hasher.update(field.as_bytes());
        }
    }
    let digest = hasher.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    (u64::from_be_bytes(bytes) & 0x7fff_ffff_ffff_ffff).max(1)
}

struct RawCeilingRows {
    machines: Vec<StableMachineRow>,
    reg_rev: Option<i64>,
    offerings: Vec<(String, i64)>,
    prefs: Vec<(String, String)>,
}

macro_rules! fetch_ceilings_backend {
    ($db:expr, $owner:expr, $machines_sql:literal) => {{
        let machines = sql::query_as($machines_sql).fetch_all(&$db.pool).await?;
        let reg_rev = sql::query_scalar(
            "SELECT MAX(revision) FROM provider_account_registries WHERE owner_user_id=$1",
        )
        .bind($owner)
        .fetch_one(&$db.pool)
        .await?;
        let offerings = sql::query_as(
            "SELECT id, MAX(revision) FROM offerings \
             WHERE owner_user_id=$1 GROUP BY id ORDER BY id ASC",
        )
        .bind($owner)
        .fetch_all(&$db.pool)
        .await?;
        let prefs = sql::query_as(
            "SELECT scope, value FROM user_preferences \
             WHERE owner_user_id=$1 ORDER BY scope ASC",
        )
        .bind($owner)
        .fetch_all(&$db.pool)
        .await?;
        RawCeilingRows {
            machines,
            reg_rev,
            offerings,
            prefs,
        }
    }};
}

impl Store {
    /// Load durable host, owner, and user ceiling snapshots for `owner_user_id`.
    /// Fails closed if no active enrolled host exists or if stored user ceiling
    /// preferences are malformed.
    pub async fn p10_authoritative_ceilings(
        &self,
        owner_user_id: &str,
    ) -> Result<P10AuthoritativeCeilings> {
        ensure!(valid_id(owner_user_id), "invalid_owner");

        let raw = match &self.backend {
            StorageBackend::Postgres(db) => fetch_ceilings_backend!(
                db,
                owner_user_id,
                "SELECT id, COALESCE(public_key, ''), platform, architecture, connection_mode \
                 FROM machines WHERE revoked_at IS NULL ORDER BY id ASC"
            ),
            StorageBackend::Sqlite(db) => fetch_ceilings_backend!(
                db,
                owner_user_id,
                "SELECT id, COALESCE(public_key, ''), platform, architecture, connection_mode \
                 FROM machines WHERE revoked_at_ms IS NULL ORDER BY id ASC"
            ),
        };

        ensure!(!raw.machines.is_empty(), "host_ceiling_unavailable");
        let host_revision = derive_stable_host_revision(&raw.machines);
        let mut enrolled_machines = BTreeSet::new();
        for (id, ..) in raw.machines {
            enrolled_machines.insert(id);
        }

        let mut owner_offerings = BTreeSet::new();
        let mut owner_revision = u64::try_from(raw.reg_rev.unwrap_or(0).max(0)).unwrap_or(0);
        for (id, rev) in raw.offerings {
            owner_offerings.insert(id);
            owner_revision = owner_revision.saturating_add(u64::try_from(rev.max(0)).unwrap_or(0));
        }

        let caps = parse_user_ceiling_caps(&raw.prefs)?;

        Ok(P10AuthoritativeCeilings {
            host_revision,
            owner_revision,
            user_revision: caps.user_revision,
            enrolled_machines,
            owner_offerings,
            max_depth: caps.max_depth,
            design_rounds: caps.design_rounds,
            implementation_rounds: caps.implementation_rounds,
            max_age_seconds: caps.max_age_seconds,
            max_cpu_millis: caps.max_cpu_millis,
            max_memory_mib: caps.max_memory_mib,
            max_slots: caps.max_slots,
        })
    }
}
