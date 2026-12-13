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
    let pin = pinned_machine(state, pins);
    row["pinned_machine"] = json!(pin);
    row["pinned_guarded"] = json!(pin.is_some_and(|id| destination::guarded(state, id)));
    Ok(row)
}

pub(crate) async fn rows(state: &AppState, owner: &str) -> Result<Vec<Value>, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store.provider_accounts(owner).await.map_err(unavailable)?;
    let shares = store.browser_shares(owner).await.map_err(unavailable)?;
    // Completed accounts keep their registry fence. Retain the full registry
    // for network policy on bindings left behind by a former member.
    let completed = store
        .completed_provider_account_revocations(owner)
        .await
        .map_err(unavailable)?;
    let mut rows = Vec::new();
    for account in &registry.accounts {
        if completed.contains(&account.id)
            || shares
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
                    .find(|a| a.id == id.account_id && !completed.contains(&a.id))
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

#[cfg(test)]
mod tests {
    use super::super::navigate_tests::{add_account, restricted_state};
    use super::*;
    use crate::store::provider_accounts::{Change, Mutation, MutationResult};

    #[tokio::test]
    async fn index_keeps_pending_revocations_and_drops_completed_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let (state, store) = restricted_state(dir.path(), &[]).await;
        let id = add_account(&store, "add", "claude-code", "Finch").await;
        let revision = store.provider_accounts("owner").await.unwrap().revision;
        let result = store
            .mutate_provider_accounts(
                "owner",
                "revoke",
                &Mutation {
                    expected_revision: revision,
                    change: Change::BeginRevocation { id: id.clone() },
                },
            )
            .await
            .unwrap();
        assert!(matches!(result, MutationResult::Applied(_)));
        let pending = rows(&state, "owner").await.unwrap();
        assert_eq!(pending[0]["id"], id.as_str());
        assert_eq!(pending[0]["deleting"], true);
        assert!(
            store
                .complete_provider_revocation("owner", "revoke")
                .await
                .unwrap()
        );
        assert!(store.provider_accounts("owner").await.unwrap().accounts[0].revoking);
        assert!(rows(&state, "owner").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn guarded_pin_is_reported_even_before_first_placement() {
        let dir = tempfile::tempdir().unwrap();
        let (state, store) = restricted_state(
            dir.path(),
            &["antigravity=alpha".into(), "claude-code=beta".into()],
        )
        .await;
        let id = add_account(&store, "add", "antigravity", "Finch").await;
        let index = rows(&state, "owner").await.unwrap();
        assert_eq!(index[0]["pinned_machine"], "alpha");
        assert_eq!(index[0]["pinned_guarded"], true);
        let read = state_value(&state, "owner", &id, None).await.unwrap();
        assert_eq!(read["pinned_machine"], "alpha");
        assert_eq!(read["guarded_machines"], json!(["alpha"]));
    }
}
