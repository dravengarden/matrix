//! Shared settlement stores the complete rows in a private before-choice
//! file. The preview identifies rows by table and position, never payload.
use super::*;
use schema::Table;
use serde_json::json;

type Row = Vec<Value>;

fn version(table: &Table, row: &[Value]) -> Result<i64> {
    let column = table.version.context("missing registry version column")?;
    row[column].as_i64().context("invalid registry version")
}

// The newer registry owns membership. Never resurrect a removed account.
// A denial from the other side still wins. Leave all unknown fields intact.
fn restrict(newer: &mut [Value], older: &[Value]) -> Result<()> {
    let parse = |row: &[Value]| -> Result<Value> {
        let raw = row[2].as_str().context("invalid account registry")?;
        let value: Value = serde_json::from_str(raw).context("invalid account registry")?;
        ensure!(value["revision"] == row[1], "registry revisions disagree");
        Ok(value)
    };
    let mut current = parse(newer)?;
    let old = parse(older)?;
    let previous = old["accounts"]
        .as_array()
        .context("missing previous accounts")?;
    let mut changed = false;
    for account in current["accounts"]
        .as_array_mut()
        .context("missing current accounts")?
    {
        let id = account["id"].as_str().context("invalid account identity")?;
        let before = previous.iter().find(|a| a["id"] == id);
        let revoking = before.is_some_and(|a| a["revoking"] == true);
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
        current["revision"] = next.into();
        newer[1] = next.into();
        newer[2] = serde_json::to_string(&current)?.into();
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
        if table.name == "provider_account_registries" {
            ensure!(
                left != right,
                "conflicting registries at revision {left} in selected row {i} and other row {j}"
            );
            let (mut newer, older) = if left > right {
                (own.clone(), row)
            } else {
                (row.clone(), &*own)
            };
            restrict(&mut newer, older)?;
            *own = newer;
        } else if right > left {
            own.clone_from(row);
        }
    }
    kept.sort_by_cached_key(|r| table.key(r));
    Ok(())
}

impl Settle for Tables {
    type With = ();
    const AFTER: &'static str = "Both copies are retained privately. Accounts missing in the older registry are disabled. Conflicting operations require investigation. No sign-in or revocation is restarted.";

    fn join(mut kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
        if let Some(other) = other {
            // Select each identity graph against the original registry revisions,
            // before applying denials can advance the chosen revision. Browser
            // shares keep their selected members and bindings. The browser
            // hook also preserves outstanding work and fences.
            identity::reconcile(&mut kept, other)?;
            browser::reconcile(&mut kept, other)?;
            for table in TABLES {
                if identity::GROUP.contains(&table.name) || browser::GROUP.contains(&table.name) {
                    continue;
                }
                let rows = kept.get_mut(table.name).context("missing registry table")?;
                reconcile(table, rows, &other[table.name])?;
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
        Value::Array(lost)
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        transfer::replace(db, rows).await
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        transfer::clear(tx)
    }
}
