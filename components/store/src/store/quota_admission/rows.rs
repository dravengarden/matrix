//! No projection of a reset into a fresh request. Include every column, including
//! nullable retry times, identity, authority, attempt counts and uncertain results.
use anyhow::{Result, ensure};
use serde_json::Value;
use sqlx::SqliteConnection;

use super::{Group, sql};
use crate::store::ledger_place::Table;

type Definition = (&'static str, &'static [&'static str]);
pub(super) type Rows = std::collections::BTreeMap<String, Vec<Value>>;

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
                "The chosen policy and admission records remain. No reservation is retried or resolved."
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
                    for key in ["state", "status", "fire_at_ms", "reset_at_ms"] {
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
