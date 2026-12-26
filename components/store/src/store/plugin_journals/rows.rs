//! Preserve the exact SQL values, including the original JSON strings whose bytes
//! the receipts attest. Decode a separate copy with the existing journal readers.
use std::collections::BTreeMap;

use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::{Journals, Tables};
use crate::{
    actor_ledger::{CoreTx, LocalCas, ObjectRef},
    store::{
        ledger_place::Table, observed_sql as sql, plugin_installations as install,
        plugin_operations as uninstall, telemetry_bindings,
    },
};

pub(super) const NAMES: [&str; 5] = [
    "plugin_install_operations",
    "plugin_install_staging_resolutions",
    "plugin_uninstall_operations",
    "plugin_uninstall_resolutions",
    "telemetry_binding_journal",
];

pub(super) fn key(name: &str) -> &'static str {
    if name == NAMES[4] {
        "slot"
    } else {
        "operation_id"
    }
}

#[derive(Default, PartialEq, Clone, serde::Serialize)]
pub(in crate::store) struct Rows([BTreeMap<String, Value>; 5]);

impl Rows {
    fn add(&mut self, index: usize, id: String, row: Value) -> Result<()> {
        ensure!(
            row[key(NAMES[index])] == id && !id.is_empty(),
            "journal key mismatch"
        );
        ensure!(
            self.0[index].insert(id, row).is_none(),
            "duplicate journal key"
        );
        Ok(())
    }

    pub(super) fn decode(&self) -> Result<Journals> {
        let [installs, staging, uninstalls, resolutions, binding] = &self.0;
        let mut history = install::History::default();
        let mut result = Journals::default();
        for (id, row) in staging {
            history.resolution(serde_json::from_value(row.clone())?)?;
            let record: install::StagingResolutionRecord = serde_json::from_value(row.clone())?;
            result.staging.insert(id.clone(), record.decode()?);
        }
        for (id, row) in installs {
            history.operation(serde_json::from_value(row.clone())?)?;
            let record: install::Record = serde_json::from_value(row.clone())?;
            result.installs.insert(id.clone(), record.decode()?);
        }
        history.open()?;
        for (id, row) in uninstalls {
            let record: uninstall::Record = serde_json::from_value(row.clone())?;
            result.uninstalls.insert(id.clone(), record.decode()?);
        }
        for (id, row) in resolutions {
            ensure!(uninstalls.contains_key(id), "orphan uninstall resolution");
            let record: uninstall::ResolutionRecord = serde_json::from_value(row.clone())?;
            result.resolutions.insert(id.clone(), record.decode()?);
        }
        for (slot, row) in binding {
            ensure!(slot == "telemetry", "unknown binding slot");
            let document: Value =
                serde_json::from_str(row["document"].as_str().context("missing binding")?)?;
            let service = document["service_id"]
                .as_str()
                .context("missing binding owner")?;
            let record: telemetry_bindings::Record = serde_json::from_value(row.clone())?;
            result.binding = Some(record.decode(service)?);
        }
        Ok(result)
    }

    pub(super) async fn main(db: &mut sqlx::SqliteConnection) -> Result<Self> {
        let mut rows = Self::default();
        for (index, name) in NAMES.into_iter().enumerate() {
            let columns: Vec<String> = sql::query_scalar("SELECT name FROM pragma_table_info($1)")
                .bind(name)
                .fetch_all(&mut *db)
                .await?;
            let pairs = columns
                .iter()
                .map(|col| format!("'{col}',{col}"))
                .collect::<Vec<_>>()
                .join(",");
            let query = format!("SELECT {},json_object({pairs}) FROM {name}", key(name));
            let values: Vec<(String, String)> = sql::query_as(&query).fetch_all(&mut *db).await?;
            for (id, text) in values {
                rows.add(index, id, serde_json::from_str(&text)?)?;
            }
        }
        Ok(rows)
    }

    pub(super) fn tables(&self) -> Vec<Table> {
        NAMES
            .into_iter()
            .zip(&self.0)
            .map(|(name, rows)| Table {
                name,
                key: if name == NAMES[4] {
                    &["slot"]
                } else {
                    &["operation_id"]
                },
                kept: &[],
                rows: rows.values().cloned().collect(),
            })
            .collect()
    }

    // Show identities and phases, never the serialized intents or receipts.
    // A replacement under the same ID also loses the old version.
    pub(super) fn describe(&self, kept: Option<&Self>) -> Vec<Value> {
        let mut facts = Vec::new();
        for (index, rows) in self.0.iter().enumerate() {
            for (id, row) in rows {
                if kept.is_some_and(|other| other.0[index].get(id) == Some(row)) {
                    continue;
                }
                facts.push(serde_json::json!({
                    "journal": NAMES[index], "id": id, "phase": row["phase"],
                    "updated_at_ms": row["updated_at_ms"],
                }));
            }
        }
        facts
    }

    pub(super) fn digest(&self) -> Result<String> {
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }

    // Stage large intents before writing their rows. Pins survive until
    // the transaction takes ownership, including on a cancelled move.
    pub(super) fn stage_objects(&self, cas: &LocalCas) -> Result<BTreeMap<String, ObjectRef>> {
        let mut objects = BTreeMap::new();
        for (id, row) in &self.0[2] {
            if let Some(intent) = row["intent"].as_str().filter(|s| s.len() > 8192) {
                objects.insert(id.clone(), cas.stage(intent.as_bytes())?);
            }
        }
        Ok(objects)
    }

    pub(super) fn write(
        &self,
        tx: &CoreTx<'_, Tables>,
        mut objects: BTreeMap<String, ObjectRef>,
    ) -> Result<()> {
        for (name, rows) in NAMES.into_iter().zip(&self.0) {
            for (id, row) in rows {
                let mut value = row.clone();
                let mut digest = None;
                if name == NAMES[2]
                    && let Some(object) = objects.remove(id)
                {
                    digest = Some(object.digest().to_owned());
                    tx.hold(id, object)?;
                    value["intent"] = Value::Null;
                }
                tx.prepare_cached("INSERT INTO core_plugin_journals_rows VALUES(?,?,?,?)")?
                    .execute(params![name, id, value.to_string(), digest])?;
            }
        }
        Ok(())
    }

    pub(super) fn home(db: &Connection, cas: &LocalCas, digest: &str) -> Result<Self> {
        let mut rows = Self::default();
        let mut query =
            db.prepare("SELECT journal,id,body,object FROM core_plugin_journals_rows")?;
        let mut found = query.query([])?;
        while let Some(row) = found.next()? {
            let name: String = row.get(0)?;
            let index = NAMES
                .iter()
                .position(|n| *n == name)
                .context("unknown journal")?;
            let mut body: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
            if let Some(object) = row.get::<_, Option<String>>(3)? {
                ensure!(
                    index == 2 && body.get("intent") == Some(&Value::Null),
                    "invalid journal object"
                );
                body["intent"] = String::from_utf8(cas.read(&object)?)?.into();
            }
            rows.add(index, row.get(1)?, body)?;
        }
        ensure!(
            rows.digest()? == digest,
            "plugin journal evidence missing or changed"
        );
        Ok(rows)
    }
}

#[cfg(test)]
impl Rows {
    // Model the receipt of the same operation after the move. Preserve the
    // CAS-backed intent, which is null only in the ledger's inline body.
    pub(super) fn finish_for_test(tx: &CoreTx<'_, Tables>) -> Result<()> {
        use crate::store::ledger_place::Domain as _;
        let mut rows = Tables::read(tx)?;
        let id = crate::plugin_operation::fixture("open").operation_id;
        rows.0[2].get_mut(&id).context("missing open operation")?["phase"] =
            Value::from("completed");
        tx.execute(
            "UPDATE core_plugin_journals_rows SET body=json_set(body,'$.phase','completed')
            WHERE journal='plugin_uninstall_operations' AND id=?",
            [&id],
        )?;
        tx.execute(
            "UPDATE core_plugin_journals_moved SET digest=?",
            [rows.digest()?],
        )?;
        Ok(())
    }
}
