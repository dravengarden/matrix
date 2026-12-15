//! Durable authoritative ceiling resolution for P10 Portolan B profiles
//! (`req-v2a108`).
//!
//! Resolves the three authoritative bounds (`[host, owner, user]`) and their
//! monotonic revisions from durable database state so neither HTTP nor MCP
//! callers can supply or inflate ceilings.

use super::types::{P10AuthoritativeCeilings, valid_id};
use crate::store::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

const PLATFORM_MAX_DEPTH: u64 = 8;
const PLATFORM_MAX_DESIGN_ROUNDS: u64 = 6;
const PLATFORM_MAX_IMPL_ROUNDS: u64 = 6;
const PLATFORM_MAX_AGE_SECONDS: u64 = 3_600;
const PLATFORM_MAX_CPU_MILLIS: u64 = 64_000;
const PLATFORM_MAX_MEMORY_MIB: u64 = 262_144;
const PLATFORM_MAX_SLOTS: u64 = 64;

fn parse_user_ceiling_caps(prefs: &[(String, String)]) -> (u64, u64, u64, u64, u64, u64, u64, u64) {
    let mut user_rev = 0_u64;
    let mut max_depth = PLATFORM_MAX_DEPTH;
    let mut design_rounds = PLATFORM_MAX_DESIGN_ROUNDS;
    let mut impl_rounds = PLATFORM_MAX_IMPL_ROUNDS;
    let mut max_age_seconds = PLATFORM_MAX_AGE_SECONDS;
    let mut max_cpu_millis = PLATFORM_MAX_CPU_MILLIS;
    let mut max_memory_mib = PLATFORM_MAX_MEMORY_MIB;
    let mut max_slots = PLATFORM_MAX_SLOTS;

    for (scope, raw) in prefs {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
            let rev = val
                .get("revision")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(1);
            user_rev = user_rev.saturating_add(rev);
            if scope == "p10_ceilings" {
                let caps = val.get("values").unwrap_or(&val);
                if let Some(v) = caps.get("max_depth").and_then(serde_json::Value::as_u64) {
                    max_depth = max_depth.min(v);
                }
                if let Some(v) = caps
                    .get("design_rounds")
                    .and_then(serde_json::Value::as_u64)
                {
                    design_rounds = design_rounds.min(v);
                }
                if let Some(v) = caps
                    .get("implementation_rounds")
                    .and_then(serde_json::Value::as_u64)
                {
                    impl_rounds = impl_rounds.min(v);
                }
                if let Some(v) = caps
                    .get("max_age_seconds")
                    .and_then(serde_json::Value::as_u64)
                {
                    max_age_seconds = max_age_seconds.min(v);
                }
                if let Some(v) = caps
                    .get("max_cpu_millis")
                    .and_then(serde_json::Value::as_u64)
                {
                    max_cpu_millis = max_cpu_millis.min(v);
                }
                if let Some(v) = caps
                    .get("max_memory_mib")
                    .and_then(serde_json::Value::as_u64)
                {
                    max_memory_mib = max_memory_mib.min(v);
                }
                if let Some(v) = caps.get("max_slots").and_then(serde_json::Value::as_u64) {
                    max_slots = max_slots.min(v);
                }
            }
        }
    }
    (
        user_rev,
        max_depth,
        design_rounds,
        impl_rounds,
        max_age_seconds,
        max_cpu_millis,
        max_memory_mib,
        max_slots,
    )
}

struct RawCeilingRows {
    machines: Vec<(String, i64)>,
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
             WHERE owner_user_id=$1 GROUP BY id ORDER BY id ASC LIMIT 512",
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
    /// Fails closed if no active enrolled host exists.
    pub async fn p10_authoritative_ceilings(
        &self,
        owner_user_id: &str,
    ) -> Result<P10AuthoritativeCeilings> {
        ensure!(valid_id(owner_user_id), "invalid_owner");

        let raw = match &self.backend {
            StorageBackend::Postgres(db) => fetch_ceilings_backend!(
                db,
                owner_user_id,
                "SELECT id, CAST(EXTRACT(EPOCH FROM updated_at) AS BIGINT) \
                 FROM machines WHERE revoked_at IS NULL ORDER BY id ASC LIMIT 301"
            ),
            StorageBackend::Sqlite(db) => fetch_ceilings_backend!(
                db,
                owner_user_id,
                "SELECT id, updated_at_ms FROM machines \
                 WHERE revoked_at_ms IS NULL ORDER BY id ASC LIMIT 301"
            ),
        };

        ensure!(!raw.machines.is_empty(), "host_ceiling_unavailable");
        let mut enrolled_machines = BTreeSet::new();
        let mut host_revision = u64::try_from(raw.machines.len()).unwrap_or(0);
        for (id, updated) in raw.machines {
            enrolled_machines.insert(id);
            host_revision = host_revision.wrapping_add(u64::try_from(updated.max(0)).unwrap_or(0));
        }

        let mut owner_offerings = BTreeSet::new();
        let mut owner_revision = u64::try_from(raw.reg_rev.unwrap_or(0).max(0)).unwrap_or(0);
        for (id, rev) in raw.offerings {
            owner_offerings.insert(id);
            owner_revision = owner_revision.saturating_add(u64::try_from(rev.max(0)).unwrap_or(0));
        }

        let (
            user_revision,
            max_depth,
            design_rounds,
            implementation_rounds,
            max_age_seconds,
            max_cpu_millis,
            max_memory_mib,
            max_slots,
        ) = parse_user_ceiling_caps(&raw.prefs);

        Ok(P10AuthoritativeCeilings {
            host_revision,
            owner_revision,
            user_revision,
            enrolled_machines,
            owner_offerings,
            max_depth,
            design_rounds,
            implementation_rounds,
            max_age_seconds,
            max_cpu_millis,
            max_memory_mib,
            max_slots,
        })
    }
}
