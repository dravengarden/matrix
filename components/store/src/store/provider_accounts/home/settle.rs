//! Shared settlement saves both sides in a private before-choice
//! file. The preview names changed fields and account labels only.
use super::*;
use schema::Table;
use serde_json::json;
use std::collections::BTreeSet;

#[cfg(test)]
mod denial_tests;
mod preview;
pub(super) mod private_copy;
#[cfg(test)]
mod private_copy_tests;
#[cfg(test)]
mod same_revision_tests;

type Row = Vec<Value>;

fn version(table: &Table, row: &[Value]) -> Result<i64> {
    let column = table.version.context("missing registry version column")?;
    row[column].as_i64().context("invalid registry version")
}

const REGISTRIES: &str = "provider_account_registries";

fn owners(rows: &Rows) -> Result<BTreeMap<&str, (usize, i64)>> {
    let mut owners = BTreeMap::new();
    for (i, row) in rows
        .get(REGISTRIES)
        .context("missing registries")?
        .iter()
        .enumerate()
    {
        let [Value::String(owner), revision, Value::String(_)] = row.as_slice() else {
            bail!("invalid registry row {i}")
        };
        ensure!(
            owners
                .insert(
                    owner.as_str(),
                    (i, revision.as_i64().context("invalid revision")?)
                )
                .is_none(),
            "duplicate owner at row {i}"
        );
    }
    Ok(owners)
}

fn parse(row: &[Value]) -> Result<Value> {
    let raw = row[2].as_str().context("invalid account registry")?;
    let value: Value = serde_json::from_str(raw)
        .ok()
        .context("invalid account registry")?;
    ensure!(value["revision"] == row[1], "registry revisions disagree");
    Ok(value)
}

// Marking a portable account alone does not bump the registry revision.
// Compare everything else including unknown fields. Reuse the original
// bytes whenever one side already has every mark.
fn equal_revision(own: &mut Row, other: &Row, revoked: &BTreeSet<String>) -> Result<()> {
    let mut a = parse(own)?;
    let mut b = parse(other)?;
    if a == b && revoked.is_empty() {
        return Ok(());
    }
    let mut changed = [false; 2];
    let left = a["accounts"].as_array_mut().context("missing accounts")?;
    let right = b["accounts"].as_array_mut().context("missing accounts")?;
    for first in &mut *left {
        let id = first["id"].as_str().context("invalid account identity")?;
        let Some(second) = right.iter_mut().find(|other| other["id"] == id) else {
            continue;
        };
        let flag = "portable_credentials";
        let marker = |v: &Value| -> Result<bool> {
            v.get(flag).map_or(Ok(false), |f| {
                f.as_bool().context("invalid portable marker")
            })
        };
        let (x, y) = (marker(first)?, marker(second)?);
        if first.get(flag) != second.get(flag) {
            for (i, account) in [first, second].into_iter().enumerate() {
                if account.get(flag).and_then(Value::as_bool) != Some(x || y) {
                    account[flag] = (x || y).into();
                    changed[i] = true;
                }
            }
        }
    }
    let missing_denial = left.iter().any(|account| {
        account["id"]
            .as_str()
            .is_some_and(|id| revoked.contains(id))
            && (account["revoking"] != true || account["enabled"] != false)
    });
    if a != b || missing_denial {
        // Both snapshots may already have callers bound to this revision.
        // Commit the selected document under a new revision, even if the
        // restrictions below make no further changes.
        return restricted(own, a, &b, revoked, true);
    }
    if changed[0] {
        own[2] = if changed[1] {
            a.to_string().into()
        } else {
            other[2].clone()
        };
    }
    Ok(())
}

fn restricted(
    newer: &mut [Value],
    mut current: Value,
    old: &Value,
    revoked: &BTreeSet<String>,
    divergent: bool,
) -> Result<()> {
    let previous = old["accounts"]
        .as_array()
        .context("missing previous accounts")?;
    let mut changed = divergent;
    let mut marked = false;
    let accounts = current["accounts"]
        .as_array_mut()
        .context("missing current accounts")?;
    // Cleanup requires the original named account, including its portable mark.
    for account in previous {
        let id = account["id"].as_str().context("invalid account identity")?;
        if (account["revoking"] == true || revoked.contains(id))
            && !accounts.iter().any(|entry| entry["id"] == id)
        {
            accounts.push(account.clone());
            changed = true;
        }
    }
    for account in &mut *accounts {
        let id = account["id"].as_str().context("invalid account identity")?;
        let before = previous.iter().find(|a| a["id"] == id);
        let revoking = account["revoking"] == true
            || before.is_some_and(|a| a["revoking"] == true)
            || revoked.contains(id);
        let disabled = !before.is_some_and(|a| a["enabled"] == true);
        if before.is_some_and(|a| a["portable_credentials"] == true)
            && account["portable_credentials"] != true
        {
            account["portable_credentials"] = true.into();
            marked = true;
        }
        if revoking && account["revoking"] != true {
            account["revoking"] = true.into();
            changed = true;
        }
        if (disabled || revoking) && account["enabled"] != false {
            account["enabled"] = false.into();
            changed = true;
        }
    }
    // An unavailable default on either side must still stop automatic selection.
    ensure!(
        current.get("defaults").is_none_or(Value::is_object),
        "invalid defaults"
    );
    if let Some(defaults) = old.get("defaults") {
        for (provider, id) in defaults.as_object().context("invalid defaults")? {
            let unavailable = |value: &Value| {
                value.as_str().is_some_and(|v| v != "default")
                    && !current["accounts"].as_array().is_some_and(|list| {
                        list.iter().any(|a| {
                            a["id"] == *value && a["enabled"] == true && a["revoking"] != true
                        })
                    })
            };
            if unavailable(id) && !unavailable(&current["defaults"][provider]) {
                current["defaults"][provider] = id.clone();
                changed = true;
            }
        }
    }
    if changed {
        // A newly restricted registry must never share a revision with the
        // original, even if a kill interrupts settlement before the other side clears.
        let next = newer[1]
            .as_i64()
            .and_then(|n| n.checked_add(1))
            .context("registry revision exhausted")?;
        for account in current["accounts"]
            .as_array_mut()
            .context("missing accounts")?
        {
            if divergent || account.get("admission_revision").is_some() {
                account["admission_revision"] = next.into();
            }
        }
        current["revision"] = next.into();
        newer[1] = next.into();
    }
    if changed || marked {
        newer[2] = serde_json::to_string(&current)?.into();
    }
    Ok(())
}

// Resolve a missing owner to disabled named defaults, never to Service.
// An empty registry cannot express this restriction, so leave the choice held.
fn close_owner(row: &mut Row, revoked: &BTreeSet<String>) -> Result<()> {
    let mut doc = parse(row)?;
    let mut defaults = doc.get("defaults").cloned().unwrap_or_else(|| json!({}));
    let map = defaults.as_object_mut().context("invalid defaults")?;
    let mut candidates = BTreeMap::new();
    for account in doc["accounts"].as_array().context("missing accounts")? {
        let provider = account["provider_id"]
            .as_str()
            .context("missing account provider")?;
        let id = account["id"].as_str().context("missing account identity")?;
        ensure!(id != "default" && !id.is_empty(), "invalid named account");
        candidates
            .entry(provider.to_owned())
            .or_insert(id.to_owned());
    }
    ensure!(
        !candidates.is_empty(),
        "Owner missing on one side. Restore a registry with named accounts before choosing."
    );
    for (provider, id) in candidates {
        if map.get(&provider).is_none_or(|v| v == "default") {
            map.insert(provider, id.into());
        }
    }
    ensure!(
        map.values()
            .all(|id| id.as_str().is_some_and(|s| s != "default")),
        "Cannot close every provider. Review the account defaults before choosing."
    );
    let changed = doc["defaults"] != defaults;
    doc["defaults"] = defaults;
    restricted(row, doc, &json!({"accounts":[]}), revoked, changed)
}

const ONE_SIDE: &str = "This owner was missing from one copy. Named accounts are disabled. After review, explicitly choose a default account or re-enable a verified account.";

// Read both lifecycles before replacing either group. A newer ready row
// cannot prove that a prior revocation was withdrawn.
fn reconcile_owners(kept: &mut Rows, other: &Rows) -> Result<()> {
    const METADATA: &str = "account_metadata";
    let mut states = BTreeMap::<String, BTreeMap<String, &str>>::new();
    for row in kept[METADATA].iter().chain(&other[METADATA]) {
        let state = row
            .get(6)
            .and_then(Value::as_str)
            .context("invalid account lifecycle")?;
        if matches!(state, "revoked" | "revoking") {
            let by_id = states
                .entry(row[0].as_str().context("missing owner")?.to_owned())
                .or_default();
            let prior = by_id
                .entry(row[1].as_str().context("missing account")?.to_owned())
                .or_insert("revoking");
            if state == "revoked" {
                *prior = "revoked";
            }
        }
    }
    let selected = owners(kept)?;
    let alternative = owners(other)?;
    let mut replace = BTreeSet::new();
    let mut registries = Vec::new();
    for owner in selected
        .keys()
        .chain(alternative.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        let denied = states
            .get(owner)
            .into_iter()
            .flat_map(|map| map.keys().cloned())
            .collect();
        let mut row = match (selected.get(owner), alternative.get(owner)) {
            (Some(&(i, rev)), Some(&(j, next))) => {
                let (mut row, prior) = if next > rev {
                    replace.insert(owner.to_owned());
                    (other[REGISTRIES][j].clone(), &kept[REGISTRIES][i])
                } else {
                    (kept[REGISTRIES][i].clone(), &other[REGISTRIES][j])
                };
                if rev == next {
                    equal_revision(&mut row,prior,&denied).with_context(|| format!("conflicting registries at revision {rev} in selected row {i} and other row {j}"))?;
                } else {
                    let current = parse(&row)?;
                    restricted(&mut row, current, &parse(prior)?, &denied, false)?;
                }
                row
            }
            (Some(&(i, _)), None) => kept[REGISTRIES][i].clone(),
            (None, Some(&(j, _))) => {
                replace.insert(owner.to_owned());
                other[REGISTRIES][j].clone()
            }
            _ => unreachable!(),
        };
        if !selected.contains_key(owner) || !alternative.contains_key(owner) {
            close_owner(&mut row, &denied)?;
        }
        registries.push(row);
    }
    identity::reconcile_owners(kept, other, &replace)?;
    browser::reconcile_owners(kept, other, &replace)?;
    for row in kept.get_mut(METADATA).context("missing metadata")? {
        if let Some(state) = row[0]
            .as_str()
            .and_then(|owner| states.get(owner))
            .and_then(|by_id| by_id.get(row[1].as_str()?))
        {
            row[6] = (*state).into();
        }
    }
    kept.insert(REGISTRIES.into(), registries);
    Ok(())
}

fn reconcile(table: &Table, kept: &mut Vec<Row>, other: &[Row]) -> Result<()> {
    let journal = matches!(
        table.name,
        "provider_account_operations"
            | "identity_link_operations"
            | "provider_login_operations"
            | "provider_account_stops"
            | "provider_account_agent_stops"
            | "provider_account_grants"
            | "provider_grant_routes"
    );
    if !journal && table.version.is_none() {
        return Ok(());
    }
    let mut index = BTreeMap::new();
    for (i, row) in kept.iter().enumerate() {
        ensure!(
            index.insert(table.key(row), i).is_none(),
            "ambiguous registry key"
        );
    }
    for (j, row) in other.iter().enumerate() {
        let key = table.key(row);
        let Some(&i) = index.get(&key) else {
            if journal
                || matches!(
                    table.name,
                    "provider_native_generations" | "provider_native_login_renewals"
                )
            {
                index.insert(key, kept.len());
                kept.push(row.clone());
            }
            continue;
        };
        let own = &mut kept[i];
        if own == row {
            continue;
        }
        if journal || table.name == "provider_native_login_renewals" {
            super::operations::merge(table, own, row).with_context(|| {
                format!(
                    "conflicting {} evidence in selected row {i} and other row {j}",
                    table.name
                )
            })?;
            continue;
        }
        let left = version(table, own)?;
        let right = version(table, row)?;
        if right > left {
            own.clone_from(row);
        }
    }
    kept.sort_by_cached_key(|r| table.key(r));
    Ok(())
}

impl Settle for Tables {
    type With = ();
    const AFTER: &'static str = "Both copies are retained privately. The choice sets the destination. For each owner with different revisions, the newer registry and its identity and browser groups continue on either choice. At the same revision, different registries use the chosen side under a new revision. Portable marks survive without a revision change on their own. Disabled, missing or revoking accounts remain unavailable. Unavailable defaults still block automatic selection. If an owner is missing on one side, review the disabled accounts and explicitly choose a default. Holds are unchanged. A retained identity link receipt can report committed even when the selected group no longer contains the link. Conflicting operations require investigation. No sign-in or revocation is restarted.";

    fn copy(rows: &Rows) -> Result<Value> {
        private_copy::copy(rows)
    }

    fn save_copy(
        home: &std::path::Path,
        header: Value,
        main: &Rows,
        there: &Rows,
    ) -> Result<std::path::PathBuf> {
        private_copy::save(home, &header, main, there)
    }

    fn join(mut kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
        if other.is_none() {
            let empty = TABLES.iter().map(|t| (t.name.into(), Vec::new())).collect();
            reconcile_owners(&mut kept, &empty)?;
        }
        if let Some(other) = other {
            reconcile_owners(&mut kept, other)?;
            for table in TABLES {
                if table.name == REGISTRIES
                    || identity::GROUP.contains(&table.name)
                    || browser::GROUP.contains(&table.name)
                {
                    continue;
                }
                let rows = kept.get_mut(table.name).context("missing registry table")?;
                reconcile(table, rows, &other[table.name])?;
                operations::check_unique(table.name, rows)?;
            }
        }
        Ok(kept)
    }

    fn facts(rows: &Rows) -> Value {
        rows.iter()
            .map(|(name, all)| (name.clone(), json!(all.len())))
            .collect()
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        let mut lost = Vec::new();
        for (side, rows) in sides.iter().enumerate() {
            for (name, all) in *rows {
                for (index, row) in all.iter().enumerate() {
                    if !joined[name].contains(row) {
                        lost.push(json!({"side":side, "table":name, "row":index}));
                    }
                }
            }
        }
        if let [main] = sides
            && let Ok(only) = owners(main)
        {
            for owner in only.keys() {
                lost.push(json!({"owner":owner,"reason":ONE_SIDE}));
            }
        }
        if let [main, home] = sides {
            preview::differences(main, home, &mut lost);
            if let (Ok(left), Ok(right)) = (owners(main), owners(home)) {
                for owner in left.keys().chain(right.keys()) {
                    if left.contains_key(owner) != right.contains_key(owner) {
                        lost.push(json!({"owner":owner,"reason":ONE_SIDE}));
                    }
                }
            }
        }
        Value::Array(lost)
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        transfer::replace(db, rows).await
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        transfer::clear(tx)
    }
}
