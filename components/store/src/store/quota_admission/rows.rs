//! No projection of a reset into a fresh request. Include every column, including
//! nullable retry times, identity, authority, attempt counts and uncertain results.
use std::collections::BTreeMap;

use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use sqlx::SqliteConnection;

use super::{Group, sql};
use crate::store::ledger_place::Table;

type Definition = (&'static str, &'static [&'static str]);
pub(super) type Rows = BTreeMap<String, Vec<Value>>;

impl Group {
    pub(super) const fn schedules(self) -> &'static [&'static str] {
        match self {
            Self::Resets => &[
                "provider_account_reset_schedules",
                "scheduled_provider_actions",
            ],
            Self::Admission => &[],
        }
    }

    pub(super) const fn after(self) -> &'static str {
        match self {
            Self::Resets => {
                "Both reset schedules are withdrawn. Timers stay off. Only the owner can schedule again. Uncertain actions remain uncertain."
            }
            Self::Admission => {
                "The chosen policy keeps reservations, spend, holds, freezes and revocations from both copies. Open operations become uncertain. Overdrawn tool grants are revoked."
            }
        }
    }

    // Identify each row by its table and primary key. Compare entire rows
    // so that replacing a value under the same key is also a loss.
    pub(super) fn describe(self, rows: &Rows, kept: Option<&Rows>) -> Value {
        let mut facts = serde_json::Map::new();
        for &(name, keys) in self.definitions() {
            let remaining: std::collections::HashSet<_> =
                kept.into_iter().flat_map(|all| &all[name]).collect();
            let entries = rows[name]
                .iter()
                .filter(|row| !remaining.contains(*row))
                .map(|row| {
                    let mut entry = serde_json::Map::new();
                    for &key in keys {
                        entry.insert(key.into(), row[key].clone());
                    }
                    for key in [
                        "state",
                        "status",
                        "fire_at_ms",
                        "reset_at_ms",
                        "bound_amount",
                        "charged_amount",
                        "limit_amount",
                        "cost_usd_micros",
                        "reserved_usd_micros",
                        "settled_usd_micros",
                        "held_usd_micros",
                        "spent_usd_micros",
                        "cap_usd_micros",
                        "revoked",
                        "revoked_at_ms",
                    ] {
                        if let Some(value) = row.get(key) {
                            entry.insert(key.into(), value.clone());
                        }
                    }
                    Value::Object(entry)
                });
            facts.insert(name.into(), Value::Array(entries.collect()));
        }
        Value::Object(facts)
    }

    // Domain::GUARDED is a static slice. Project the names from the same
    // definitions that read and return the rows, including empty tables.
    pub(super) const fn table_names<const N: usize>(self) -> [&'static str; N] {
        let definitions = self.definitions();
        let mut names = [""; N];
        let mut i = 0;
        while i < definitions.len() {
            names[i] = definitions[i].0;
            i += 1;
        }
        names
    }

    // Parent rows before the rows that reference them.
    pub(super) const fn definitions(self) -> &'static [Definition] {
        match self {
            Self::Resets => &[
                (
                    "provider_account_reset_schedules",
                    &["owner_id", "account_id"],
                ),
                ("scheduled_provider_actions", &["provider"]),
                ("provider_action_logs", &["id"]),
            ],
            Self::Admission => &[
                ("p10_account_grants", &["owner_user_id", "grant_id"]),
                ("p10_admission_freezes", &["scope", "capability"]),
                ("p10_admission_records", &["owner_user_id", "admission_id"]),
                (
                    "p10_management_profiles",
                    &["owner_user_id", "kind", "slug", "revision"],
                ),
                (
                    "p10_profile_bindings",
                    &[
                        "owner_user_id",
                        "target_kind",
                        "target_id",
                        "target_revision",
                        "profile_kind",
                    ],
                ),
                (
                    "p10_reservation_ledger",
                    &[
                        "owner_user_id",
                        "operation_id",
                        "effect_id",
                        "pool",
                        "window_id",
                        "kind",
                    ],
                ),
                (
                    "passive_spend_ledger",
                    &["owner_user_id", "receipt_id", "contribution_key"],
                ),
                ("specialized_tool_grants", &["owner_user_id", "grant_id"]),
                ("specialized_tool_holds", &["owner_user_id", "operation_id"]),
            ],
        }
    }

    pub(super) async fn read(self, db: &mut SqliteConnection) -> Result<Rows> {
        let mut rows = Rows::new();
        for &(name, key) in self.definitions() {
            let columns: Vec<String> =
                sql::query_scalar("SELECT name FROM pragma_table_info($1) ORDER BY cid")
                    .bind(name)
                    .fetch_all(&mut *db)
                    .await?;
            ensure!(
                !columns.is_empty()
                    && columns
                        .iter()
                        .all(|s| s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')),
                "unexpected schema for {name}"
            );
            let fields = columns
                .iter()
                .map(|s| format!("'{s}',\"{s}\""))
                .collect::<Vec<_>>()
                .join(",");
            let query = format!(
                "SELECT json_object({fields}) FROM {name} ORDER BY {}",
                key.join(",")
            );
            let entries: Vec<String> = sql::query_scalar(&query).fetch_all(&mut *db).await?;
            let entries = entries
                .iter()
                .map(|row| serde_json::from_str(row))
                .collect::<Result<_, _>>()?;
            rows.insert(name.to_owned(), entries);
        }
        Ok(rows)
    }

    pub(super) fn tables(self, rows: &Rows) -> Result<Vec<Table>> {
        self.definitions()
            .iter()
            .map(|&(name, key)| {
                let entries = rows
                    .get(name)
                    .ok_or_else(|| anyhow::anyhow!("missing {name}"))?;
                Ok(Table {
                    name,
                    key,
                    kept: &[],
                    rows: entries.clone(),
                })
            })
            .collect()
    }
}

const RESERVATIONS: &str = "p10_reservation_ledger";
const SPEND: &str = "passive_spend_ledger";
const HOLDS: &str = "specialized_tool_holds";
const GRANTS: &str = "specialized_tool_grants";
const ACCOUNTS: &str = "p10_account_grants";
const FREEZES: &str = "p10_admission_freezes";

fn protections() -> impl Iterator<Item = Definition> {
    Group::Admission
        .definitions()
        .iter()
        .copied()
        .filter(|(name, _)| {
            matches!(
                *name,
                RESERVATIONS | SPEND | HOLDS | GRANTS | ACCOUNTS | FREEZES
            )
        })
}

fn number(row: &Value, field: &str) -> Result<i64> {
    row[field]
        .as_i64()
        .with_context(|| format!("missing {field}"))
}

// Match the budget calculation in admission_ledger and the two tool grant
// counters. At equal amounts keep an unresolved obligation ahead of a receipt.
fn counted(table: &str, row: &Value) -> Result<(i64, bool)> {
    Ok(match (table, row["state"].as_str()) {
        (RESERVATIONS, Some("non_dispatch")) | (HOLDS, Some("released")) => (0, false),
        (RESERVATIONS, Some("final")) => (number(row, "charged_amount")?, false),
        (RESERVATIONS, _) => (number(row, "bound_amount")?, true),
        (HOLDS, Some("settled")) => (number(row, "settled_usd_micros")?, false),
        (HOLDS, _) => (number(row, "reserved_usd_micros")?, true),
        (SPEND, _) => (row["cost_usd_micros"].as_i64().unwrap_or(-1), false),
        _ => anyhow::bail!("not an amount table"),
    })
}

fn dispatch_evidence(row: &Value) -> bool {
    row["dispatched"] == 1 || matches!(row["state"].as_str(), Some("dispatched" | "final"))
}

fn combine(name: &str, kept: &mut Value, other: &Value) -> Result<()> {
    // The larger amount can come from a prepared row. A dispatch or a
    // receipt on either side still rules out releasing it as non-dispatch.
    let dispatched = name == RESERVATIONS && (dispatch_evidence(kept) || dispatch_evidence(other));
    let replace = match name {
        RESERVATIONS | HOLDS | SPEND => counted(name, other)? > counted(name, kept)?,
        ACCOUNTS => kept["revoked_at_ms"].is_null() && !other["revoked_at_ms"].is_null(),
        GRANTS => kept["revoked"] == 0 && other["revoked"] == 1,
        FREEZES => kept["state"] != "frozen" && other["state"] == "frozen",
        _ => unreachable!(),
    };
    if replace {
        kept.clone_from(other);
    }
    if dispatched
        && matches!(
            kept["state"].as_str(),
            Some("prepared" | "dispatched" | "unknown")
        )
    {
        kept["dispatched"] = 1.into();
    }
    Ok(())
}

// The protected tables all have TEXT keys. Preserve SQLite's key order so
// the shared form can compare the committed Main rows with the joined rows.
pub(super) fn protect_admission(kept: &mut Rows, other: Option<&Rows>) -> Result<()> {
    for (name, keys) in protections() {
        let key = |row: &Value| {
            keys.iter()
                .map(|&k| {
                    row[k]
                        .as_str()
                        .map(str::to_owned)
                        .context("missing admission key")
                })
                .collect::<Result<Vec<_>>>()
        };
        let entries = kept.get_mut(name).context("missing admission table")?;
        let mut merged = BTreeMap::new();
        for row in entries.drain(..) {
            merged.insert(key(&row)?, row);
        }
        for row in other.into_iter().flat_map(|rows| &rows[name]) {
            let id = key(row)?;
            if let Some(existing) = merged.get_mut(&id) {
                combine(name, existing, row)?;
                continue;
            }
            // A choice never grants access from the discarded copy. A tool
            // grant is also the required parent of its accounting history.
            if (name == ACCOUNTS && row["revoked_at_ms"].is_null())
                || (name == FREEZES && row["state"] != "frozen")
            {
                continue;
            }
            let mut added = row.clone();
            if name == GRANTS {
                added["revoked"] = 1.into();
            }
            merged.insert(id, added);
        }
        for mut row in merged.into_values() {
            match (name, row["state"].as_str()) {
                (RESERVATIONS, Some("prepared" | "dispatched")) => row["state"] = "unknown".into(),
                (HOLDS, Some("held")) => row["state"] = "uncertain".into(),
                _ => {}
            }
            entries.push(row);
        }
    }
    recount(kept)
}

fn recount(rows: &mut Rows) -> Result<()> {
    let mut totals = BTreeMap::new();
    let grant_key = |row: &Value| -> Result<(String, String)> {
        Ok((
            row["owner_user_id"]
                .as_str()
                .context("missing owner")?
                .to_owned(),
            row["grant_id"]
                .as_str()
                .context("missing grant")?
                .to_owned(),
        ))
    };
    for hold in &rows[HOLDS] {
        let (amount, pending) = counted(HOLDS, hold)?;
        let (spent, held) = totals.entry(grant_key(hold)?).or_insert((0_i64, 0_i64));
        let counter = if pending { held } else { spent };
        *counter = counter.checked_add(amount).context("tool grant overflow")?;
    }
    for grant in rows.get_mut(GRANTS).context("missing grants")? {
        let (spent, held) = totals.remove(&grant_key(grant)?).unwrap_or_default();
        grant["spent_usd_micros"] = spent.into();
        grant["held_usd_micros"] = held.into();
        let total = spent.checked_add(held).context("tool grant overflow")?;
        if total > number(grant, "cap_usd_micros")? {
            // Two independent histories can exceed the original cap. SQLite
            // requires the total to fit. Retire the grant permanently and
            // leave exactly zero headroom for this accounting record.
            grant["revoked"] = 1.into();
            grant["cap_usd_micros"] = total.into();
        }
    }
    ensure!(totals.is_empty(), "tool hold without a grant");
    Ok(())
}

pub(super) async fn persist_protections(db: &mut SqliteConnection, rows: &Rows) -> Result<()> {
    for (name, key) in protections() {
        Table {
            name,
            key,
            kept: &[],
            rows: rows[name].clone(),
        }
        .upsert(db)
        .await?;
    }
    Ok(())
}
