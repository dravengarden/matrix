//! Shadow the exact three-key legacy reader. The group stays the source of
//! truth for routing, including ordering, null resets and effort defaults.
use super::{EffectivePolicy, Floor, Input, registry::Resource, snapshot::canonical};
use crate::store::{
    PostgresStorage, SqliteStorage, StorageBackend, Store,
    agents::{home::change::Change, source::ProfileHead},
    observed_sql as sql,
    portolan::defaults,
};
use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

fn identity(owner: &str, provider: &str) -> Result<String> {
    let key = Sha256::digest(canonical(&("defaults", owner, provider))?.as_bytes());
    Ok(crate::model::short_id::mint_deterministic(
        "pol",
        &key,
        crate::model::short_id::TIER_L,
    ))
}

pub fn project([tools, _, budget]: &[Value; 3]) -> Result<EffectivePolicy> {
    let calls = &tools["calls"];
    let mut denials = super::Names::new();
    for (name, value) in [
        ("calls", &calls["enabled"]),
        ("images", &calls["images"]),
        ("self_images", &calls["self_images"]),
        ("memory_tools", &tools["memory"]["tools"]),
        ("memory_recall", &tools["memory"]["recall"]),
    ] {
        if !value.as_bool().context("unknown permission")? {
            denials.insert(name.into());
        }
    }
    let mut targets = super::Names::new();
    let inherited = !denials.contains("calls") && calls.get("targets").is_none();
    if !denials.contains("calls") && !inherited {
        for target in calls["targets"].as_array().context("unknown targets")? {
            targets.insert(
                target["agent"]
                    .as_str()
                    .context("invalid target")?
                    .to_owned(),
            );
        }
    }
    Ok(EffectivePolicy {
        denials,
        targets: (!inherited).then_some(targets),
        concurrency: Some(serde_json::from_value(calls["max_concurrent"].clone())?),
        delegation: Some(if calls["enabled"] == true {
            serde_json::from_value(budget["max_per_turn"].clone())?
        } else {
            0
        }),
        ..Default::default()
    })
}

const HEAD: &str = "SELECT revision,payload,digest FROM policy_profiles WHERE owner_user_id=$1 AND id=$2 ORDER BY revision DESC LIMIT 1";

macro_rules! shadow {
    ($storage:ty,$backend:ty) => {
        impl $storage {
            /// Returns the change of the catalog, if there is one.
            pub(in crate::store) async fn shadow_defaults(
                &self,
                tx: &mut sqlx::Transaction<'_, $backend>,
                owner: &str,
                provider: &str,
            ) -> Result<Option<Change>> {
                let id = identity(owner, provider)?;
                let mut values = [Value::Null, Value::Null, Value::Null];
                let mut revisions = [0i64; 3];
                for (i, key) in defaults::keys(provider).into_iter().enumerate() {
                    if let Some((revision, value)) =
                        sql::query_as("SELECT revision,value FROM settings WHERE key=$1")
                            .bind(key)
                            .fetch_optional(&mut **tx)
                            .await?
                    {
                        revisions[i] = revision;
                        values[i] = value;
                    }
                }
                let content = crate::digest::hex_sha256(canonical(&values)?.as_bytes());
                let resolved = defaults::effective(provider, values)?;
                let resource = Resource::Defaults {
                    revisions,
                    content,
                    policy: project(&resolved)?,
                };
                let prior: Option<(i64, String, String)> = sql::query_as(HEAD)
                    .bind(owner)
                    .bind(&id)
                    .fetch_optional(&mut **tx)
                    .await?;
                let expected = if let Some((n, payload, digest)) = prior {
                    ensure!(
                        crate::digest::hex_sha256(payload.as_bytes()) == digest,
                        "invalid defaults profile"
                    );
                    let (
                        1,
                        Resource::Defaults {
                            revisions: previous,
                            ..
                        },
                    ) = serde_json::from_str::<(u8, Resource)>(&payload)?
                    else {
                        anyhow::bail!("invalid defaults profile")
                    };
                    if previous == revisions {
                        ensure!(
                            resource.payload()? == (digest, payload),
                            "defaults parity mismatch"
                        );
                        return Ok(None);
                    }
                    if previous.iter().zip(revisions).any(|(old, new)| *old > new) {
                        return Ok(None);
                    }
                    n
                } else {
                    0
                };
                self.append_resource(tx, owner, &resource, Some((&id, expected)), false)
                    .await?;
                Ok(Some(Change::Defaults {
                    id,
                    resource: Box::new(resource),
                    expected,
                }))
            }
        }
    };
}
shadow!(PostgresStorage, sqlx::Postgres);
shadow!(SqliteStorage, sqlx::Sqlite);

impl Store {
    /// Let the profile in the ledger follow the defaults of a provider, which
    /// are in the main Store. Until it does, both differ and `global_floor`
    /// refuses.
    pub(in crate::store) async fn follow_defaults(
        &self,
        owner: &str,
        provider: &str,
    ) -> Result<()> {
        let turn = self.change_catalog().await?;
        macro_rules! follow {
            ($db:expr) => {{
                let mut tx = $db
                    .policy_write_tx("policy_profiles::follow_defaults")
                    .await?;
                if let Some(change) = $db.shadow_defaults(&mut tx, owner, provider).await? {
                    $db.commit_catalog(tx, &turn, owner, change, &[]).await?;
                }
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => follow!(db),
            StorageBackend::Sqlite(db) => follow!(db),
        }
        Ok(())
    }

    pub async fn global_floor(
        &self,
        owner: &str,
        provider: &str,
        legacy: EffectivePolicy,
    ) -> Result<Floor> {
        let id = identity(owner, provider)?;
        let row = self.catalog().await?.profile_head(owner, &id).await?;
        if let Some(ProfileHead {
            revision: n,
            payload,
            digest,
            ..
        }) = row
        {
            let (1, Resource::Defaults { policy, .. }) =
                serde_json::from_str::<(u8, Resource)>(&payload)?
            else {
                anyhow::bail!("invalid defaults profile")
            };
            ensure!(
                crate::digest::hex_sha256(payload.as_bytes()) == digest && policy == legacy,
                "defaults parity mismatch"
            );
            return Ok(Floor {
                kind: Input::Global,
                id,
                revision: u64::try_from(n)?,
                policy,
            });
        }
        Ok(Floor {
            kind: Input::Global,
            id: provider.into(),
            revision: 1,
            policy: legacy,
        })
    }
}

#[test]
fn inherited_targets_and_explicit_denial_are_distinct() {
    let mut group = [
        serde_json::json!({"memory":{"tools":true,"recall":false},"calls":{"enabled":true,"images":false,"self_images":false,"max_concurrent":2}}),
        Value::Null,
        serde_json::json!({"max_per_turn":3}),
    ];
    assert_eq!(project(&group).unwrap().targets, None);
    group[0]["calls"]["targets"] = serde_json::json!([]);
    assert_eq!(project(&group).unwrap().targets, Some(super::Names::new()));
    group[0]["calls"]["targets"] = Value::Null;
    assert!(project(&group).is_err());
}
