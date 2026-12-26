use super::*;
use crate::store::session_lineage::purge_list::SessionRows;
use rusqlite::OptionalExtension as _;

// A pending operation may already have reached its Machine. Never turn a
// snapshot into a reason to dispatch, including on return to an older reader.
pub(super) fn hold(value: &mut Value) -> Result<()> {
    let operation = value["operation_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .context("missing logout operation")?
        .to_owned();
    for target in value["targets"]
        .as_array_mut()
        .context("missing logout targets")?
    {
        match target["state"].as_str() {
            Some("pending" | "unconfirmed") => {
                if target["operation_id"].as_str().is_none_or(str::is_empty) {
                    target["operation_id"] = json!(operation);
                }
                target["state"] = json!("unconfirmed");
                target["dispatched"] = json!(true);
            }
            Some("signed_out" | "failed" | "cancelled") => {}
            _ => anyhow::bail!("unknown logout outcome"),
        }
    }
    Ok(())
}

fn freeze(rows: &mut Rows) -> Result<()> {
    for (key, text, _, _) in rows {
        if key.starts_with(LOGOUT) {
            let mut record: Value = serde_json::from_str(text)?;
            let before = record.clone();
            hold(&mut record)?;
            if record != before {
                *text = serde_json::to_string(&record)?;
            }
        }
    }
    Ok(())
}

impl Settle for Tables {
    type With = ();
    const AFTER: &'static str = "Defaults follow the chosen side together. The newest logout keeps uncertain targets from both sides on hold. Keep the latest update failures and earliest historical cutoff.";

    fn join(mut kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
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
        freeze(&mut kept)?;
        Ok(kept)
    }

    // The operational record stays intact. A private evidence file must
    // never contain login request IDs or hashes of Machine keys.
    fn copy(rows: &Rows) -> Result<Value> {
        let mut copy = rows.clone();
        for (key, text, _, _) in &mut copy {
            if key.starts_with(LOGOUT) {
                let mut record: Value = serde_json::from_str(text)?;
                for target in record["targets"]
                    .as_array_mut()
                    .context("missing logout targets")?
                {
                    let fields = target.as_object_mut().context("invalid logout target")?;
                    fields.remove("recipient_fingerprint");
                    fields.remove("login_request_id");
                }
                *text = serde_json::to_string(&record)?;
            }
        }
        Ok(serde_json::to_value(copy)?)
    }

    fn facts(rows: &Rows) -> Value {
        json!({"settings":rows.len(),"logout_records":rows.iter().filter(|r|r.0.starts_with(LOGOUT)).count(),
               "cutoff":rows.iter().find(|r|r.0==SINCE).map(|r|&r.1)})
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        json!({"replaced":sides.iter().flat_map(|side|side.iter()).filter(|r| !joined.contains(r)).count()})
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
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
    let decode = |row: &Row| -> Result<_> {
        let mut record: Value = serde_json::from_str(&row.1)?;
        let revision = record["revision"]
            .as_i64()
            .context("missing control revision")?;
        hold(&mut record)?;
        Ok((revision, record))
    };
    let (a, mut base) = decode(kept)?;
    let (b, mut previous) = decode(other)?;
    ensure!(
        a != b || base["operation_id"] == previous["operation_id"],
        "different logout operations for one control revision"
    );
    if b > a {
        kept.clone_from(other);
        std::mem::swap(&mut base, &mut previous);
    }
    let targets = base["targets"]
        .as_array_mut()
        .context("missing logout targets")?;
    for target in previous["targets"]
        .as_array()
        .context("missing logout targets")?
    {
        if target["state"] != "unconfirmed" {
            continue;
        }
        let same = targets.iter_mut().find(|t| {
            t["machine_id"] == target["machine_id"] && t["generation"] == target["generation"]
        });
        match same {
            Some(current) if current["state"] == "unconfirmed" => {}
            Some(current) => current.clone_from(target),
            None => targets.push(target.clone()),
        }
    }
    kept.1 = serde_json::to_string(&base)?;
    Ok(())
}

impl Return for Tables {
    async fn write_main(store: &Store, mut rows: Rows) -> Result<()> {
        let old = Self::read_main(store).await?;
        let original = rows.clone();
        freeze(&mut rows)?;
        ensure!(
            rows.iter().any(|r| r.0 == SINCE),
            "missing historical cutoff"
        );
        if rows != old || rows != original {
            let home = Self::place(store).looked().context("missing Home")?;
            let copy = json!({"domain":Self::NAME,"at_ms":chrono::Utc::now().timestamp_millis(),
                "main":Self::copy(&old)?,"home":Self::copy(&original)?});
            tokio::task::spawn_blocking(move || write_copy(&home, Self::NAME, copy)).await??;
        }
        transfer::settle::give_back::<Self>(store, rows).await
    }

    async fn check_main(store: &Store, mut rows: Rows) -> Result<()> {
        freeze(&mut rows)?;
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
