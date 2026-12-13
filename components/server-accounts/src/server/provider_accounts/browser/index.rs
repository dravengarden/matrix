//! Owner-scoped browser summaries. Read cached observations only. Never
//! serialize a placement, instance or the internal profile key here.
use super::*;
use crate::store::provider_accounts::browser_shares::Member;

pub(super) fn pinned_machine<'a>(state: &'a AppState, pins: &[&str]) -> Option<&'a str> {
    pins.iter()
        .find_map(|provider| state.supervisor.single_allowed_runtime_machine(provider))
        .filter(|machine| families::pinned_machine_allowed(state, pins, machine).is_ok())
}

fn unavailable(error: impl std::fmt::Display) -> &'static str {
    tracing::warn!(%error, "browser index lookup failed");
    "unavailable"
}

fn member(account: &Account) -> Value {
    json!({"id":account.id,"label":account.label,"provider":account.provider_id,
           "browser_enabled":account.browser_enabled})
}

async fn summary(
    state: &AppState,
    owner: &str,
    key: &ProviderAccountId,
    pins: &[&str],
    mut row: Value,
) -> Result<Value, &'static str> {
    let placements = state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .browser_placements(owner, key)
        .await
        .map_err(unavailable)?;
    let observed = preferred(current_observations(state, key));
    let mut machines = Vec::new();
    for machine in observed
        .iter()
        .map(|o| &o.machine_id)
        .chain(placements.iter().map(|p| &p.machine_id))
    {
        if !machines.contains(machine) {
            machines.push(machine.clone());
        }
    }
    row["machines"] = json!(
        machines
            .iter()
            .map(|id| json!({"machine_id":id,"guarded":destination::guarded(state,id)}))
            .collect::<Vec<_>>()
    );
    row["state"] = json!(observed.map(|o| o.event.state));
    row["pinned"] = json!(!pins.is_empty());
    row["pinned_machine"] = json!(pinned_machine(state, pins));
    Ok(row)
}

pub(crate) async fn rows(state: &AppState, owner: &str) -> Result<Vec<Value>, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store.provider_accounts(owner).await.map_err(unavailable)?;
    let shares = store.browser_shares(owner).await.map_err(unavailable)?;
    let mut rows = Vec::new();
    for account in &registry.accounts {
        if shares
            .membership(&Member::account(account.id.clone()))
            .is_some()
        {
            continue;
        }
        let row = json!({"origin":"account","id":account.id,"label":account.label,
            "accounts":[member(account)],"deleting":account.revoking});
        rows.push(
            summary(
                state,
                owner,
                &account.id,
                &families::pins(&account.provider_id),
                row,
            )
            .await?,
        );
    }
    for share in &shares.shares {
        let accounts: Vec<_> = shares
            .members_of(&share.share_id)
            .iter()
            .filter_map(|m| {
                let Member::Account(id) = &m.member;
                registry
                    .accounts
                    .iter()
                    .find(|a| a.id == id.account_id)
                    .map(member)
            })
            .collect();
        let identities = network::share_identities(&shares, &share.share_id, &registry);
        let pins = identities
            .as_deref()
            .map(families::pinned)
            .unwrap_or_default();
        let row = json!({"origin":"shared","id":share.share_id,"label":share.label,
            "accounts":accounts,"revision":share.revision,"deleting":share.deleting_ms.is_some()});
        rows.push(summary(state, owner, &share.browser_key, &pins, row).await?);
    }
    Ok(rows)
}
