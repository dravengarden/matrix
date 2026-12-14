//! Only a completed signed collector can attest a common upstream pool.
//! Session notices and passive headers never enter this path.
use super::*;

pub(super) async fn record(
    state: &AppState,
    owner: &str,
    id: &ProviderAccountId,
    result: &mut Result<Value, &'static str>,
) {
    let (Some(store), Ok(value)) = (state.store.as_ref(), result) else {
        return;
    };
    let Some(at) = value["observed_at_ms"].as_i64() else {
        return;
    };
    let Some(buckets) = value
        .get_mut("rate_limits")
        .and_then(|r| r.get_mut("rateLimitsByLimitId"))
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    let mut evidence = Vec::new();
    for (meter, bucket) in buckets {
        let Some(raw) = bucket
            .as_object_mut()
            .and_then(|b| b.remove("verified_pool_key"))
        else {
            continue;
        };
        if let Some(key) = raw
            .as_str()
            .filter(|k| !k.trim().is_empty() && k.len() <= 256)
            && !meter.is_empty()
            && meter.len() <= 128
            && !meter.eq_ignore_ascii_case("unknown")
            && evidence.len() < 64
        {
            evidence.push((meter.clone(), key.to_owned()));
        }
    }
    if evidence.is_empty() {
        return;
    }
    let Ok(registry) = store.provider_accounts(owner).await else {
        return;
    };
    let Ok(groups) = store
        .account_groups(owner, &registry, |provider| {
            metadata::group_method(state, provider)
        })
        .await
    else {
        return;
    };
    let Some(group) = groups.get(id.as_str()) else {
        return;
    };
    for (meter, key) in evidence {
        let qualified = format!("{}:{key}", group.vendor);
        if store
            .record_verified_pool(owner, id.as_str(), &meter, at, &qualified)
            .await
            .is_err()
        {
            tracing::warn!("verified quota observation could not be recorded");
        }
    }
}
