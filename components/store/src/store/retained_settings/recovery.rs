use super::*;
use crate::store::session_lineage::purge_list::SessionRows;
use rusqlite::OptionalExtension as _;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Review {
    Ordinary,
    Choice,
    Conflict,
}

fn note(target: &mut Value, message: &str) {
    let detail = target["detail"].as_str().unwrap_or_default();
    if !detail.lines().any(|line| line == message) {
        target["detail"] = if detail.is_empty() {
            json!(message)
        } else {
            json!(format!("{detail}\n{message}"))
        };
    }
}

// A pending operation may already have reached its Machine. Never turn a
// snapshot into a reason to dispatch, including on return to an older reader.
fn hold(value: &mut Value, review: Review) -> Result<()> {
    let operation = value["operation_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .context("missing logout operation")?
        .to_owned();
    for target in value["targets"]
        .as_array_mut()
        .context("missing logout targets")?
    {
        ensure!(
            target["machine_id"].is_string() && target["generation"].is_u64(),
            "invalid logout target"
        );
        match target["state"].as_str() {
            Some("pending" | "unconfirmed") => {}
            Some("signed_out" | "failed" | "cancelled") => {
                if review != Review::Conflict {
                    continue;
                }
            }
            _ if review == Review::Ordinary => anyhow::bail!("unknown logout outcome"),
            _ => {
                let message = format!("Unrecognized logout state {}", target["state"]);
                note(target, &message);
            }
        }
        if target["operation_id"].as_str().is_none_or(str::is_empty) {
            target["operation_id"] = json!(operation);
        }
        target["state"] = json!("unconfirmed");
        target["dispatched"] = json!(true);
    }
    Ok(())
}

fn decode(key: &str, text: &str) -> Result<(i64, Value)> {
    let record: Value = serde_json::from_str(text).with_context(|| format!("invalid {key}"))?;
    let revision = record["revision"]
        .as_i64()
        .with_context(|| format!("missing revision for {key}"))?;
    Ok((revision, record))
}

pub(super) fn read_logout(key: &str, text: &str) -> Result<Value> {
    let (_, mut record) = decode(key, text)?;
    hold(&mut record, Review::Ordinary).with_context(|| format!("invalid {key}"))?;
    Ok(record)
}

fn freeze(rows: &mut Rows, review: Review) -> Result<()> {
    for (key, text, _, _) in rows {
        if key.starts_with(LOGOUT) {
            let (_, mut record) = decode(key, text)?;
            let before = record.clone();
            hold(&mut record, review).with_context(|| format!("invalid {key}"))?;
            if record != before {
                *text = serde_json::to_string(&record)?;
            }
        }
    }
    Ok(())
}

fn redacted(text: &str) -> Result<Value> {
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
    const AFTER: &'static str = "Defaults follow the chosen side together. Conflicting logout operations at the same revision put all targets on hold. Other logouts keep uncertain targets from both sides. Keep the latest update failures and earliest historical cutoff.";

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
        freeze(&mut kept, Review::Choice)?;
        Ok(kept)
    }

    // The operational record stays intact. A private evidence file must
    // never contain login request IDs or hashes of Machine keys.
    fn copy(rows: &Rows) -> Result<Value> {
        let mut copy = rows.clone();
        for (key, text, _, _) in &mut copy {
            if key.starts_with(LOGOUT) {
                let record = redacted(text).with_context(|| format!("invalid {key}"))?;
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
    let (a, mut base) = decode(&kept.0, &kept.1)?;
    let (b, mut previous) = decode(&other.0, &other.1)?;
    let conflict = a == b && base["operation_id"] != previous["operation_id"];
    let account = kept.0.strip_prefix(LOGOUT).context("expected logout key")?;
    let canonical = conflict
        && previous["operation_id"] == crate::account_controls::logout_operation_id(account, a);
    // Prefer the operation a retry would derive. If neither matches, retain
    // the person's chosen record and hold every target on both sides.
    if b > a || canonical {
        kept.clone_from(other);
        std::mem::swap(&mut base, &mut previous);
    }
    let review = if conflict {
        Review::Conflict
    } else {
        Review::Choice
    };
    for record in [&mut base, &mut previous] {
        hold(record, review).with_context(|| format!("invalid {}", kept.0))?;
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
            Some(current) if current["state"] == "unconfirmed" => {
                if current["operation_id"] != target["operation_id"] {
                    let message = format!(
                        "Other logout operation {}",
                        target["operation_id"]
                            .as_str()
                            .context("missing operation")?
                    );
                    note(current, &message);
                }
                if let Some(detail) = target["detail"].as_str() {
                    for line in detail
                        .lines()
                        .filter(|s| s.starts_with("Unrecognized logout state "))
                    {
                        note(current, line);
                    }
                }
            }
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
        freeze(&mut rows, Review::Ordinary)?;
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
        freeze(&mut rows, Review::Ordinary)?;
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
