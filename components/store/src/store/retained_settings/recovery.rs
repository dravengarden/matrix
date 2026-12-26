use super::*;
use crate::store::session_lineage::purge_list::SessionRows;
use rusqlite::OptionalExtension as _;

// A read can display an outstanding operation, but must never restart it.
pub(super) fn read_logout(text: &str) -> Result<Value> {
    logout::readable(text)?;
    let mut record: Value = serde_json::from_str(text)?;
    let operation = record["operation_id"].clone();
    for target in record["targets"]
        .as_array_mut()
        .context("invalid logout targets")?
    {
        if matches!(target["state"].as_str(), Some("pending" | "unconfirmed")) {
            if target["operation_id"].is_null() {
                target["operation_id"] = operation.clone();
            }
            target["state"] = json!("unconfirmed");
            target["dispatched"] = json!(true);
        }
    }
    Ok(record)
}

fn redacted(text: &str) -> Result<Value> {
    logout::readable(text)?;
    let mut record: Value = serde_json::from_str(text)?;
    for target in record
        .get_mut("targets")
        .and_then(Value::as_array_mut)
        .context("missing logout targets")?
    {
        let fields = target.as_object_mut().context("invalid logout target")?;
        fields.remove("recipient_fingerprint");
        fields.remove("login_request_id");
    }
    Ok(record)
}

fn preview(row: &Row) -> Value {
    let account = row.0.strip_prefix(LOGOUT).unwrap_or(&row.0);
    let Ok(record) = redacted(&row.1) else {
        return json!({"account":account, "invalid":true});
    };
    let targets: Vec<_> = record["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            json!({"machine_id":t["machine_id"],"generation":t["generation"],
            "operation_id":t["operation_id"],"state":t["state"],
            "dispatched":t["dispatched"],"detail":t["detail"]})
        })
        .collect();
    json!({"account":account, "operation_id":record["operation_id"],
        "revision":record["revision"],"targets":targets})
}

impl Settle for Tables {
    type With = ();
    const AFTER: &'static str = "Defaults follow the chosen side together. An unresolved or unreadable logout prevents either choice. Keep the latest completed logout. Keep the latest update failures and earliest historical cutoff.";

    fn join(mut kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
        logout::check(&kept, other)?;
        for row in other.into_iter().flatten() {
            let logout = row.0.starts_with(LOGOUT);
            if !logout && row.0 != SINCE && !row.0.starts_with(FAILURE) {
                continue;
            }
            match kept.binary_search_by(|r| r.0.cmp(&row.0)) {
                Err(i) => kept.insert(i, row.clone()),
                Ok(i) if logout => merge_logout(&mut kept[i], row)?,
                Ok(i) => {
                    let a = number(&kept[i]);
                    let b = number(row);
                    if b.is_some_and(|n| {
                        a.is_none_or(|old| if row.0 == SINCE { n < old } else { n > old })
                    }) {
                        kept[i].clone_from(row);
                    }
                }
            }
        }
        Ok(kept)
    }

    // The operational record stays intact. A private evidence file must
    // never contain login request IDs or hashes of Machine keys.
    fn copy(rows: &Rows) -> Result<Value> {
        let mut copy = rows.clone();
        for (key, text, _, _) in &mut copy {
            if key.starts_with(LOGOUT) {
                let record = redacted(text)?;
                *text = serde_json::to_string(&record)?;
            }
        }
        Ok(serde_json::to_value(copy)?)
    }

    fn facts(rows: &Rows) -> Value {
        let logouts: Vec<_> = rows
            .iter()
            .filter(|r| r.0.starts_with(LOGOUT))
            .map(preview)
            .collect();
        json!({"settings":rows.len(),"logout_records":logouts.len(),"logouts":logouts,
               "cutoff":rows.iter().find(|r|r.0==SINCE).map(|r|&r.1)})
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        let mut changes = Vec::new();
        for (side, rows) in ["main", "home"].into_iter().zip(sides) {
            for row in *rows {
                let after = joined
                    .binary_search_by(|r| r.0.cmp(&row.0))
                    .ok()
                    .map(|i| &joined[i]);
                if after == Some(row) {
                    continue;
                }
                let mut item = json!({"side":side,"key":row.0});
                if row.0.starts_with(LOGOUT) {
                    item["old"] = preview(row);
                    item["new"] = after.map_or(Value::Null, preview);
                }
                changes.push(item);
            }
        }
        json!({"replaced":changes.len(),"changes":changes})
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        // Recheck the outgoing Main records under the replacing transaction.
        let old:Rows=sql::query_as("SELECT key,value,revision,updated_at_ms FROM settings WHERE key GLOB 'provider_account_logout:*'")
            .fetch_all(&mut *db).await?;
        logout::check_return(rows, &old)?;
        sql::query(concat!("DELETE FROM settings WHERE ", owned!("key")))
            .execute(&mut *db)
            .await?;
        for (key, value, revision, at) in rows {
            sql::query(
                "INSERT INTO settings(key,value,revision,updated_at_ms) VALUES($1,$2,$3,$4)",
            )
            .bind(key)
            .bind(value)
            .bind(revision)
            .bind(at)
            .execute(&mut *db)
            .await?;
        }
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute("DELETE FROM core_retained_settings", [])?;
        tx.execute("DELETE FROM core_retained_moved", [])?;
        Ok(())
    }
}

fn number(row: &Row) -> Option<i64> {
    serde_json::from_str::<i64>(&row.1).ok().filter(|n| *n >= 0)
}

// The record operation makes a retry of the current block idempotent.
// A target may still belong to an earlier block on the same Machine.
fn merge_logout(kept: &mut Row, other: &Row) -> Result<()> {
    if document_revision(other)? > document_revision(kept)? {
        kept.clone_from(other);
    }
    Ok(())
}

fn document_revision(row: &Row) -> Result<i64> {
    serde_json::from_str::<Value>(&row.1)?["revision"]
        .as_i64()
        .context("missing logout revision")
}

impl Return for Tables {
    async fn write_main(store: &Store, rows: Rows) -> Result<()> {
        let old = Self::read_main(store).await?;
        logout::check_return(&rows, &old)?;
        ensure!(
            rows.iter().any(|r| r.0 == SINCE),
            "missing historical cutoff"
        );
        if rows != old {
            let home = Self::place(store).looked().context("missing Home")?;
            let copy = json!({"domain":Self::NAME,"at_ms":chrono::Utc::now().timestamp_millis(),
                "main":Self::copy(&old)?,"home":Self::copy(&rows)?});
            tokio::task::spawn_blocking(move || write_copy(&home, Self::NAME, copy)).await??;
        }
        transfer::settle::give_back::<Self>(store, rows).await
    }

    async fn check_main(store: &Store, rows: Rows) -> Result<()> {
        logout::check(&rows, None)?;
        ensure!(
            Self::read_main(store).await? == rows,
            "settings changed during return"
        );
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute("INSERT OR REPLACE INTO core_retained_returned SELECT singleton,generation FROM core_retained_moved",[])?;
        <Self as Settle>::clear(tx)
    }
}

fn clocks(db: &Connection) -> Result<BTreeMap<String, i64>> {
    let text: Option<String> = db
        .query_row(
            "SELECT value FROM core_retained_settings WHERE key=?",
            [DORMANT],
            |row| row.get(0),
        )
        .optional()?;
    Ok(text
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or_default())
}

// The setting itself is global, so keep DELETE fenced even after the move.
// A session purge removes only its entry in the authoritative map. The
// fenced session_dormant_since in Main keeps its ID and time until return.
impl SessionRows for Tables {
    fn sessions(db: &Connection) -> Result<Vec<String>> {
        Ok(clocks(db)?.into_keys().collect())
    }
    fn forget(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        let mut map = clocks(tx)?;
        if map.remove(session).is_some() {
            tx.execute(
                "UPDATE core_retained_settings SET value=?, revision=revision+1 WHERE key=?",
                params![serde_json::to_string(&map)?, DORMANT],
            )?;
        }
        Ok(())
    }
}
