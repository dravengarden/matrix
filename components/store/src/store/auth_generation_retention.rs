//! Account-scoped credential retention snapshots. These are pins and
//! supersession evidence, not session admission or a login operation.
use super::{StorageBackend, Store};
use crate::provider_account::ProviderAccountId;
use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result, ensure};

pub type SessionAuthGeneration = (String, String, ProviderAccountId, u64);

/// One native login lineage's Controller admission state. Even without any
/// sessions, its effective bound login must remain available for new ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAuthRetentionSnapshot {
    pub machine_id: String,
    pub provider_id: String,
    pub account_id: ProviderAccountId,
    pub active_generation: Option<u64>,
    pub blocked: bool,
}

impl Store {
    /// Every unpurged Session pins its exact account's generation, including
    /// soft-deleted rows and rows the Hub removed before its write settled.
    /// Both engines execute exactly the same query.
    pub async fn session_auth_generations(&self) -> Result<Vec<SessionAuthGeneration>> {
        let sql = "SELECT DISTINCT machine_id, provider, provider_account_id, provider_auth_generation \
                   FROM sessions WHERE provider_auth_generation IS NOT NULL \
                   UNION SELECT s.machine_id, a.provider, a.provider_account_id, a.provider_auth_generation \
                   FROM session_agents a JOIN sessions s ON s.id=a.session_id \
                   WHERE a.provider_auth_generation IS NOT NULL";
        let rows: Vec<(String, String, String, i64)> = match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(sql).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as(sql).fetch_all(&db.pool).await?,
        };
        rows.into_iter()
            .map(|(machine, provider, account, generation)| {
                let generation = u64::try_from(generation)?;
                ensure!(generation > 0, "invalid Session auth generation");
                Ok((
                    machine,
                    provider,
                    account.parse().map_err(anyhow::Error::msg)?,
                    generation,
                ))
            })
            .collect()
    }

    /// Enumerate native lineages even when they have no Sessions. Reuse the
    /// same effective-login selection as creation (including fallback across
    /// abandoned replacements). Read these snapshots *before* Session pins:
    /// a registration racing the scan can pin an older generation only before
    /// a newer login binds, and that registration is durable before binding.
    pub async fn native_auth_retention_snapshots(
        &self,
    ) -> Result<Vec<NativeAuthRetentionSnapshot>> {
        let sql = "SELECT owner_user_id, account_id, machine_id FROM provider_native_generations";
        let scopes: Vec<(String, String, String)> = match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(sql).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as(sql).fetch_all(&db.pool).await?,
        };
        let mut snapshots = Vec::with_capacity(scopes.len());
        for (owner, account, machine_id) in scopes {
            let account_id: ProviderAccountId = account.parse().map_err(anyhow::Error::msg)?;
            let registry = self.provider_accounts(&owner).await?;
            let account = registry
                .accounts
                .iter()
                .find(|account| account.id == account_id)
                .context("native lineage has no account registry record")?;
            let active = self
                .native_login_for_session(&owner, &account_id, &machine_id)
                .await?;
            let active_generation = active
                .map(|(_, completion)| {
                    ensure!(
                        completion.profile.provider_id == account.provider_id,
                        "native retention Provider scope mismatch"
                    );
                    Ok(completion.profile.generation)
                })
                .transpose()?;
            let blocked = !account.available()
                || self
                    .native_login_pending(&owner, &account_id, &machine_id)
                    .await?;
            snapshots.push(NativeAuthRetentionSnapshot {
                machine_id,
                account_id,
                provider_id: account.provider_id.clone(),
                active_generation,
                blocked,
            });
        }
        Ok(snapshots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    async fn session_auth_generation_retention_contract(url: &str) {
        use base64::Engine as _;
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect(url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let token = store
            .create_machine_enrollment("ovh", "Fixture", 60)
            .await
            .unwrap();
        let key = base64::engine::general_purpose::STANDARD.encode(
            x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([12; 32])).as_bytes(),
        );
        store
            .consume_machine_enrollment(&token, &format!("ssh-ed25519 {key}"), &key)
            .await
            .unwrap();
        let first: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        let second: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        let records = [
            ("hawk", "codex", ProviderAccountId::default(), Some(1)),
            ("hawk", "codex", first.clone(), Some(1)),
            ("hawk", "codex", second.clone(), Some(1)),
            ("ovh", "codex", first.clone(), Some(2)),
            ("hawk", "grok", first.clone(), Some(3)),
            ("hawk", "codex", first.clone(), Some(1)), // DISTINCT
            ("hawk", "codex", second, None),
        ];
        let mut expected = BTreeSet::new();
        for (index, (machine, provider, account, generation)) in records.into_iter().enumerate() {
            let mut meta = super::super::fixtures::session(&format!("retention-{index}"));
            meta.machine_id = machine.into();
            meta.provider = provider.into();
            meta.provider_account_id = account.clone();
            meta.provider_auth_generation = generation;
            store.insert_session(&meta).await.unwrap();
            if let Some(generation) = generation {
                expected.insert((machine.to_owned(), provider.to_owned(), account, generation));
            }
        }
        store.delete_session("retention-3").await.unwrap();
        assert_eq!(
            store
                .session_auth_generations()
                .await
                .unwrap()
                .into_iter()
                .collect::<BTreeSet<_>>(),
            expected
        );
        assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
        expected.remove(&("ovh".into(), "codex".into(), first, 2));
        assert_eq!(
            store
                .session_auth_generations()
                .await
                .unwrap()
                .into_iter()
                .collect::<BTreeSet<_>>(),
            expected
        );
    }

    #[tokio::test]
    async fn sqlite_session_auth_generation_retention() {
        session_auth_generation_retention_contract("sqlite::memory:").await;
    }

    #[allow(clippy::too_many_lines)] // One cross-backend admission fixture and its transitions.
    async fn native_auth_generation_retention_contract(url: &str) {
        use crate::provider_account::{NativeIdentity, NativeProfileReceipt};
        use crate::store::provider_accounts::{Change, Mutation, MutationResult, logins};
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect(url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let owner = "retention-owner";
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                owner,
                "create",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "claude-code".into(),
                        label: "Fixture".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create account")
        };
        let account_id = created.account_id;
        let input = logins::Request {
            account_id: account_id.clone(),
            machine_id: "hawk".into(),
            provider_version: "1".into(),
            generation_digest: "fixture".into(),
            method: "fixture".into(),
        };
        // Seed a committed receipt; no actual login process or vault involved.
        let mut first = store
            .claim_native_provider_login(owner, "first", &input)
            .await
            .unwrap()
            .receipt;
        first.native_binding_revision = Some(created.registry.revision);
        first.dispatch_recipient_fingerprint = Some("fixture".into());
        first.native_completion = Some(logins::NativeCompletion {
            machine_id: input.machine_id.clone(),
            recipient_fingerprint: "fixture".into(),
            profile: NativeProfileReceipt {
                account_id: account_id.clone(),
                provider_id: "claude-code".into(),
                request_id: first.request_id.clone(),
                generation: 1,
                method: input.method.clone(),
                provider_version: input.provider_version.clone(),
                generation_digest: input.generation_digest.clone(),
                auth_contract_fingerprint: "fixture".into(),
                identity: NativeIdentity {
                    authority: "fixture".into(),
                    subject: "fixture".into(),
                    tenant: None,
                },
            },
        });
        let query = "UPDATE provider_login_operations SET value=$1 WHERE owner_user_id=$2 AND operation_id='first'";
        let encoded = serde_json::to_string(&first).unwrap();
        match &store.backend {
            StorageBackend::Postgres(db) => {
                sql::query(query)
                    .bind(&encoded)
                    .bind(owner)
                    .execute(&db.pool)
                    .await
                    .unwrap();
            }
            StorageBackend::Sqlite(db) => {
                sql::query(query)
                    .bind(&encoded)
                    .bind(owner)
                    .execute(&db.pool)
                    .await
                    .unwrap();
            }
        }
        let current = NativeAuthRetentionSnapshot {
            machine_id: "hawk".into(),
            provider_id: "claude-code".into(),
            account_id,
            active_generation: Some(1),
            blocked: false,
        };
        assert_eq!(
            store.native_auth_retention_snapshots().await.unwrap(),
            vec![current.clone()]
        );
        store
            .claim_native_provider_login(owner, "pending", &input)
            .await
            .unwrap();
        assert_eq!(
            store.native_auth_retention_snapshots().await.unwrap(),
            vec![NativeAuthRetentionSnapshot {
                active_generation: None,
                blocked: true,
                ..current.clone()
            }]
        );
        store.cancel_provider_login(owner, "pending").await.unwrap();
        assert_eq!(
            store.native_auth_retention_snapshots().await.unwrap(),
            vec![current]
        );
    }

    #[tokio::test]
    async fn sqlite_native_auth_generation_retention() {
        native_auth_generation_retention_contract("sqlite::memory:").await;
    }
}

#[cfg(test)]
async fn retired_agents_pin_their_auth_generation_contract(url: &str) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let mut meta = crate::store::fixtures::session("retired-pin");
    meta.provider_auth_generation = Some(7);
    store.insert_session(&meta).await.unwrap();
    crate::store::fixtures::advance_agent(&store, &meta.id, 2, "claude-code", "default", None)
        .await;
    let pins = store.session_auth_generations().await.unwrap();
    assert!(pins.iter().any(|(_, p, _, g)| p == "codex" && *g == 7));
    assert!(
        pins.iter()
            .any(|(_, p, _, g)| p == "claude-code" && *g == 2)
    );
}

#[cfg(test)]
#[tokio::test]
async fn retired_agents_pin_their_auth_generation() {
    retired_agents_pin_their_auth_generation_contract("sqlite::memory:").await;
}
