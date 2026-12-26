//! Evidence from a trusted verifier, never a label or a client assertion.
use super::{BTreeMap, Result, StorageBackend, Store, ensure, mint_m, sql};

impl Store {
    /// A verifier must supply the exact observation and a vendor-qualified
    /// upstream key. A conflicting assertion cannot overwrite prior evidence.
    pub async fn record_verified_pool(
        &self,
        owner: &str,
        account: &str,
        meter: &str,
        observed: i64,
        key: &str,
    ) -> Result<()> {
        ensure!(
            observed > 0
                && !meter.trim().is_empty()
                && !meter.eq_ignore_ascii_case("unknown")
                && !key.trim().is_empty(),
            "incomplete evidence"
        );
        both!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            // Mint a meter-specific sibling, never promote the P1 unknown pool.
            sql::query("INSERT INTO quota_pools(owner_user_id,quota_pool_id,entitlement_id,meter_kind,revision)
                SELECT p.owner_user_id,$3,p.entitlement_id,$4,1 FROM provider_accounts p
                JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id AND e.source_account_id=p.account_id
                JOIN identities i ON i.owner_user_id=e.owner_user_id AND i.identity_id=e.identity_id AND i.vendor=e.vendor AND i.source_account_id=p.account_id
                WHERE p.owner_user_id=$1 AND p.account_id=$2
                ON CONFLICT(owner_user_id,entitlement_id,meter_kind) DO NOTHING")
                .bind(owner).bind(account).bind(mint_m("qpl")).bind(meter).execute(&mut *tx).await?;
            let digest = crate::digest::hex_sha256(&serde_json::to_vec(&(owner, key))?);
            let stored=sql::query("INSERT INTO quota_observation_pools(owner_user_id,quota_pool_id,meter,observed_at_ms,verified_pool_key)
                SELECT q.owner_user_id,q.quota_pool_id,$3,$4,$5 FROM quota_pools q
                JOIN provider_accounts p ON p.owner_user_id=q.owner_user_id AND p.entitlement_id=q.entitlement_id
                WHERE p.owner_user_id=$1 AND p.account_id=$2 AND q.meter_kind=$3 AND q.meter_kind<>'unknown'
                ON CONFLICT(owner_user_id,quota_pool_id,meter,observed_at_ms) DO UPDATE SET verified_pool_key=excluded.verified_pool_key
                WHERE quota_observation_pools.verified_pool_key=excluded.verified_pool_key")
                .bind(owner).bind(account).bind(meter).bind(observed).bind(digest).execute(&mut *tx).await?;
            ensure!(stored.rows_affected() == 1, "pool evidence mismatch");
            sql::commit(tx).await?;
            Ok(())
        })
    }

    pub async fn verified_pools(
        &self,
        owner: &str,
        account: &str,
        observed: i64,
    ) -> Result<BTreeMap<String, String>> {
        let query="SELECT v.meter,v.verified_pool_key FROM quota_observation_pools v
        JOIN quota_pools q ON q.owner_user_id=v.owner_user_id AND q.quota_pool_id=v.quota_pool_id AND q.meter_kind=v.meter
        JOIN entitlements e ON e.owner_user_id=q.owner_user_id AND e.entitlement_id=q.entitlement_id
        JOIN provider_accounts p ON p.owner_user_id=e.owner_user_id AND p.entitlement_id=e.entitlement_id AND p.account_id=e.source_account_id
        WHERE v.owner_user_id=$1 AND p.account_id=$2 AND v.observed_at_ms=$3 AND q.meter_kind<>'unknown'";
        let rows: Vec<(String, String)> = both!(self, db, {
            sql::query_as(query)
                .bind(owner)
                .bind(account)
                .bind(observed)
                .fetch_all(&db.pool)
                .await?
        });
        Ok(rows.into_iter().collect())
    }
}
