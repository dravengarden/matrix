//! Shared settlement stores the complete rows in a private before-choice
//! file. The preview names changed fields and account labels only.
use super::*;
use schema::Table;
use serde_json::json;
use std::collections::BTreeSet;

mod preview;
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
    let value: Value = serde_json::from_str(raw).context("invalid account registry")?;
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
        return restricted(own, a, &b, Some(revoked));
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

// The newer registry owns membership. Never resurrect a removed account.
// A denial from the other side still wins. Leave all unknown fields intact.
fn restrict(newer: &mut [Value], older: &[Value]) -> Result<()> {
    let current = parse(newer)?;
    restricted(newer, current, &parse(older)?, None)
}

fn restricted(
    newer: &mut [Value],
    mut current: Value,
    old: &Value,
    revoked: Option<&BTreeSet<String>>,
) -> Result<()> {
    let divergent = revoked.is_some();
    let previous = old["accounts"]
        .as_array()
        .context("missing previous accounts")?;
    let mut changed = divergent;
    let accounts = current["accounts"]
        .as_array_mut()
        .context("missing current accounts")?;
    // Cleanup requires the original named account, including its portable mark.
    // Carry only closed entries across an equal-revision membership difference.
    if let Some(denied) = revoked {
        for account in previous {
            let id = account["id"].as_str().context("invalid account identity")?;
            if (account["revoking"] == true || denied.contains(id))
                && !accounts.iter().any(|entry| entry["id"] == id)
            {
                accounts.push(account.clone());
            }
        }
    }
    for account in &mut *accounts {
        let id = account["id"].as_str().context("invalid account identity")?;
        let before = previous.iter().find(|a| a["id"] == id);
        let revoking = account["revoking"] == true
            || before.is_some_and(|a| a["revoking"] == true)
            || revoked.is_some_and(|ids| ids.contains(id));
        let disabled = !before.is_some_and(|a| a["enabled"] == true);
        if revoking && account["revoking"] != true {
            account["revoking"] = true.into();
            changed = true;
        }
        if (disabled || revoking) && account["enabled"] != false {
            account["enabled"] = false.into();
            changed = true;
        }
    }
    if changed {
        // A newly restricted registry must never share a revision with the
        // original, even if a kill interrupts settlement before the other side clears.
        let next = newer[1]
            .as_i64()
            .and_then(|n| n.checked_add(1))
            .context("registry revision exhausted")?;
        if divergent {
            // Leave unavailable defaults in place. Removing one would allow
            // resolve_in_scope to fall back to a sibling or the Service account.
            for account in accounts {
                account["admission_revision"] = next.into();
            }
        }
        current["revision"] = next.into();
        newer[1] = next.into();
        newer[2] = serde_json::to_string(&current)?.into();
    }
    Ok(())
}

// A lifecycle denial may be present even when the selected metadata
// still says ready. Keep the selected identity and only strengthen its
// lifecycle. A missing metadata row must not lift the registry denial.
fn lifecycle_denials(kept: &mut Rows, other: &Rows, owner: &str) -> BTreeSet<String> {
    const METADATA: &str = "account_metadata";
    let mut denials = BTreeMap::new();
    for row in kept[METADATA]
        .iter()
        .chain(&other[METADATA])
        .filter(|row| row[0] == owner)
    {
        if let (Some(id), Some(state @ ("revoking" | "revoked"))) =
            (row[1].as_str(), row[6].as_str())
        {
            let prior = denials.entry(id.to_owned()).or_insert("revoking");
            if state == "revoked" {
                *prior = "revoked";
            }
        }
    }
    if let Some(metadata) = kept.get_mut(METADATA) {
        for row in metadata.iter_mut().filter(|row| row[0] == owner) {
            if let Some(state) = row[1].as_str().and_then(|id| denials.get(id)) {
                row[6] = (*state).into();
            }
        }
    }
    denials.into_keys().collect()
}

// Pick the authoritative side for all dependent tables before restrict
// changes a revision. Absent owners stay absent on the chosen side.
fn reconcile_owners(kept: &mut Rows, other: &Rows) -> Result<()> {
    let selected = owners(kept)?;
    let alternative = owners(other)?;
    let mut replace = BTreeSet::new();
    let mut pairs = Vec::new();
    for (owner, (i, rev)) in selected {
        let Some(&(j, next)) = alternative.get(owner) else {
            continue;
        };
        let order = next.cmp(&rev);
        if order.is_gt() {
            replace.insert(owner.to_owned());
        }
        pairs.push((i, j, rev, order));
    }
    identity::reconcile_owners(kept, other, &replace)?;
    browser::reconcile_owners(kept, other, &replace)?;
    for (i, j, revision, order) in pairs {
        let mut own = kept[REGISTRIES][i].clone();
        let row = &other[REGISTRIES][j];
        match order {
            std::cmp::Ordering::Equal => {
                let owner = own[0].as_str().context("missing registry owner")?;
                let revoked = lifecycle_denials(kept, other, owner);
                equal_revision(&mut own, row, &revoked).with_context(|| {
                    format!("conflicting registries at revision {revision} in selected row {i} and other row {j}")
                })?;
            }
            std::cmp::Ordering::Greater => {
                let older = std::mem::replace(&mut own, row.clone());
                restrict(&mut own, &older)?;
            }
            std::cmp::Ordering::Less => restrict(&mut own, row)?,
        }
        kept.get_mut(REGISTRIES).context("missing registries")?[i] = own;
    }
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
    const AFTER: &'static str = "Both copies are retained privately. The choice sets the destination. For each owner with different revisions, the newer registry and its identity and browser groups continue on either choice. At the same revision, different registries use the chosen side under a new revision. Portable marks survive without a revision change on their own. Disabled, missing or revoking accounts remain unavailable. Unavailable defaults still block automatic selection. Holds are unchanged. A retained identity link receipt can report committed even when the selected group no longer contains the link. Conflicting operations require investigation. No sign-in or revocation is restarted.";

    fn join(mut kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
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
        if let [main, home] = sides {
            preview::differences(main, home, &mut lost);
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
