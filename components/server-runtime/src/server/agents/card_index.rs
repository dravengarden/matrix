//! Apply the same admission as Get, once per distinct backend and Account.
//! Only portable definition fields and decision inputs enter the index.
use super::*;
use std::collections::BTreeMap;

async fn policy(
    state: &AccountsState,
    owner: &str,
    registry: &Registry,
    backend: &str,
    account: &str,
) -> Option<(String, ProviderManifest)> {
    let admitted = catalog::admit_account(state, registry, backend, account)
        .await
        .ok()?;
    let id = account.parse().ok()?;
    let allowed = initiated::effective_use(state, owner, &admitted.0, &id).await;
    (allowed == crate::store::provider_accounts::agent_use::AgentInitiatedUse::Allow)
        .then_some(admitted)
}

pub async fn card_decisions(
    state: &AppState,
    owner: &str,
    registry: &Registry,
    ids: &[String],
    reserved_pairs: usize,
) -> Result<Vec<Value>> {
    let rows = store(state)?.card_agent_decisions(owner, ids).await?;
    let mut policies = BTreeMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let key = (&row.backend, &row.account);
        let pair = (key.0.clone(), key.1.clone());
        if !policies.contains_key(&pair) {
            ensure!(
                policies.len() < reserved_pairs,
                "Agent policy index changed"
            );
            let decision = policy(&state.accounts, owner, registry, key.0, key.1).await;
            policies.insert(pair.clone(), decision);
        }
        let model = json!(row.model);
        let effort = json!(row.effort);
        let usable = !row.archived
            && policies[&pair].as_ref().is_some_and(|(provider, m)| {
                catalog::check_preset(provider, m, row.preset.as_deref(), &model, &effort).is_ok()
            });
        let tools: Vec<String> = serde_json::from_str(&row.tools)?;
        let skills: Vec<String> = serde_json::from_str(&row.skills)?;
        let definition: Value =
            serde_json::from_str(&crate::store::portolan::agent_index_projection(
                &row.id, &row.name, &tools, &skills, &model, &effort,
            )?)?;
        let account = registry
            .accounts
            .iter()
            .any(|a| a.id.as_str() == row.account)
            .then_some(row.account);
        out.push(json!({"id":row.id,"name":row.name,"archived":row.archived,"runtime":row.runtime,"account_id":account,"usable":usable,"definition":definition}));
    }
    Ok(out)
}
