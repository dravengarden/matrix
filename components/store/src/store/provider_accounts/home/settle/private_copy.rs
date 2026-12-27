//! Only the private recovery file uses this projection. Never feed it back
//! into a registry writer. Compare withheld evidence before publishing.
use super::*;
use crate::store::provider_accounts as accounts;
use serde::de::DeserializeOwned;
use std::{
    fs,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

const UNKNOWN: &str =
    "unclassified account operation or registry data; review the original records before choosing";

// Older registry snapshots can omit defaults and account presentation fields.
fn registry(doc: &Value) -> bool {
    doc.as_object().is_some_and(|fields| {
        fields
            .keys()
            .all(|k| matches!(k.as_str(), "accounts" | "revision" | "defaults"))
    }) && doc["revision"].is_i64()
        && doc.get("defaults").is_none_or(|v| {
            v.as_object()
                .is_some_and(|m| m.values().all(Value::is_string))
        })
        && doc["accounts"].as_array().is_some_and(|list| {
            list.iter().all(|a| {
                a["id"].is_string()
                    && a["enabled"].is_boolean()
                    && a.as_object().is_some_and(|fields| {
                        fields.iter().all(|(k, v)| match k.as_str() {
                            "id" | "label" | "provider_id" => v.is_string(),
                            "identity_fingerprint" => v.is_string() || v.is_null(),
                            "admission_revision" => v.is_i64() || v.is_null(),
                            "enabled" | "revoking" | "browser_enabled" | "portable_credentials" => {
                                v.is_boolean()
                            }
                            _ => false,
                        })
                    })
            })
        })
}

// Value keeps only the last duplicate member. Never preserve opaque bytes
// containing fields hidden by that conversion. Count separators only after
// serde has accepted the JSON, skipping strings including escaped quotes.
fn members(raw: &str) -> usize {
    let mut quoted = false;
    let mut bytes = raw.bytes();
    let mut count = 0;
    while let Some(byte) = bytes.next() {
        match byte {
            b'\\' if quoted => {
                bytes.next();
            }
            b'"' => quoted = !quoted,
            b':' if !quoted => count += 1,
            _ => (),
        }
    }
    count
}

fn typed<T: DeserializeOwned>(raw: &str) -> bool {
    serde_json::from_str::<T>(raw).is_ok()
}

fn account_operation(raw: &str, doc: &Value, slot: &Value) -> bool {
    // Receipt intentionally tolerates future fields in authoritative storage.
    // A recovery file may contain only fields whose producers we know.
    typed::<accounts::Receipt>(raw)
        && registry(&doc["registry"])
        && doc.as_object().is_some_and(|fields| {
            fields.keys().all(|k| match k.as_str() {
                "registry"
                | "account_id"
                | "revocation_completed"
                | "revocation"
                | "remote_wipes"
                | "local_wipes"
                | "login_stops"
                | "browser_revocations"
                | "account_removals"
                | "browser_share_id"
                | "portable_wipe"
                | "portable_remote_wipes" => true,
                "retirement" => {
                    slot.as_str()
                        .is_some_and(|s| s.starts_with("browser-retire:"))
                        && doc[k].as_object().is_some_and(|r| r.len() == 2)
                        && serde_json::from_value::<accounts::browser_placements::Retirement>(
                            doc[k].clone(),
                        )
                        .is_ok()
                }
                _ => false,
            })
        })
}

fn agent_stop(raw: &str, doc: &Value) -> bool {
    use accounts::revocation::agent_stops::AgentStop;
    doc.as_object().is_some_and(|m| m.len() == 2)
        && match serde_json::from_str::<AgentStop>(raw) {
            Ok(AgentStop::Current { .. }) => true,
            Ok(AgentStop::Retired { exit }) => {
                exit.as_object().is_some_and(|m| m.len() == 3)
                    && ["tree_exited", "stops_settled", "admission_released"]
                        .iter()
                        .all(|k| exit[*k].is_boolean())
            }
            Err(_) => false,
        }
}

fn classified(name: &str, row: &[Value], raw: &str, doc: &Value) -> bool {
    match name {
        REGISTRIES => registry(doc),
        "provider_browser_shares" => typed::<accounts::browser_shares::PendingReset>(raw),
        "identity_link_operations" => {
            row[6] == "committed"
                && (typed::<accounts::identities::IdentityChange>(raw)
                    || (doc.as_object().is_some_and(|m| m.len() == 5)
                        && doc["unlink"] == true
                        && ["revocation_operation_id", "account_id", "member", "primary"]
                            .iter()
                            .all(|k| doc[*k].is_string())))
        }
        "provider_account_operations" => account_operation(raw, doc, &row[1]),
        "provider_account_grants" => typed::<accounts::grants::Receipt>(raw),
        "provider_login_operations" => typed::<accounts::logins::Receipt>(raw),
        "provider_account_stops" => typed::<accounts::revocation::stops::Evidence>(raw),
        "provider_account_agent_stops" => agent_stop(raw, doc),
        _ => false,
    }
}

// Only table name, row ordinal and fixed field names leave this module.
// Paths (including machine and operation identifiers) are comparison keys only.
type Fields = BTreeMap<Vec<String>, Value>;
type Evidence = BTreeMap<(&'static str, String), (usize, Fields)>;

fn redact(doc: &mut Value, path: &mut Vec<String>, fields: &mut Fields) -> Result<()> {
    match doc {
        Value::Object(obj) => {
            let mut withheld = Vec::new();
            for (k, v) in obj.iter_mut() {
                path.push(k.clone());
                if matches!(
                    k.as_str(),
                    "identity_fingerprint"
                        | "recipient_fingerprint"
                        | "dispatch_recipient_fingerprint"
                        | "candidate_fingerprint"
                        | "auth_contract_fingerprint"
                ) {
                    ensure!(v.is_string() || v.is_null(), UNKNOWN);
                    if !v.is_null() {
                        ensure!(fields.insert(path.clone(), v.take()).is_none(), UNKNOWN);
                        withheld.push(k.clone());
                    }
                } else {
                    redact(v, path, fields)?;
                }
                path.pop();
            }
            for k in withheld {
                obj.remove(&k);
            }
        }
        Value::Array(list) => {
            for (i, item) in list.iter_mut().enumerate() {
                path.push(
                    item["id"]
                        .as_str()
                        .map_or_else(|| i.to_string(), str::to_owned),
                );
                redact(item, path, fields)?;
                path.pop();
            }
        }
        _ => (),
    }
    Ok(())
}

fn project(rows: &Rows) -> Result<(Value, Evidence)> {
    ensure!(rows.len() == TABLES.len(), UNKNOWN);
    let mut projected = rows.clone();
    let mut evidence = Evidence::new();
    for table in TABLES {
        let name = table.name;
        for (index, row) in projected
            .get_mut(name)
            .context(UNKNOWN)?
            .iter_mut()
            .enumerate()
        {
            ensure!(row.len() == table.columns.split(',').count(), UNKNOWN);
            let key = if name == "provider_grant_routes" {
                json!(&row[1..]).to_string()
            } else {
                table.key(row)
            };
            let mut fields = Fields::new();
            for (i, column) in table.columns.split(',').enumerate() {
                match column {
                    "fingerprint" | "request_hash" | "commitment" if !row[i].is_null() => {
                        ensure!(row[i].is_string(), UNKNOWN);
                        fields.insert(vec![column.into()], row[i].take());
                    }
                    "result" if name == "identity_link_operations" => (),
                    "pending_reset" if row[i].is_null() => (),
                    "value" | "result" | "request" | "pending_reset" => {
                        let raw = row[i].as_str().context(UNKNOWN)?;
                        let mut doc: Value = serde_json::from_str(raw).ok().context(UNKNOWN)?;
                        ensure!(
                            members(raw) == members(&doc.to_string())
                                && classified(name, row, raw, &doc),
                            UNKNOWN
                        );
                        let before = fields.len();
                        redact(&mut doc, &mut vec![column.into()], &mut fields)?;
                        if fields.len() != before {
                            row[i] = doc.to_string().into();
                        }
                    }
                    _ => ensure!(
                        row[i].is_null() || row[i].is_string() || row[i].is_i64(),
                        UNKNOWN
                    ),
                }
            }
            ensure!(
                evidence.insert((name, key), (index, fields)).is_none(),
                UNKNOWN
            );
        }
    }
    Ok((json!(projected), evidence))
}

pub(super) fn copy(rows: &Rows) -> Result<Value> {
    Ok(project(rows)?.0)
}

fn omissions(main: &Evidence, home: &Evidence, retained: &Evidence) -> Result<Value> {
    let mut facts = Vec::new();
    for key in main.keys().chain(home.keys()).collect::<BTreeSet<_>>() {
        let left = main.get(key);
        let right = home.get(key);
        let paths = left
            .into_iter()
            .chain(right)
            .flat_map(|(_, fields)| fields.keys())
            .collect::<BTreeSet<_>>();
        for path in paths {
            let a = left.and_then(|(_, m)| m.get(path));
            let b = right.and_then(|(_, m)| m.get(path));
            let saved = retained.get(key).and_then(|(_, fields)| fields.get(path));
            ensure!(
                a.is_none_or(|v| Some(v) == saved) && b.is_none_or(|v| Some(v) == saved),
                "account evidence differs; retain both originals for review"
            );
            facts.push(json!({"table":key.0,"field":path.last(),"main_row":left.map(|r|r.0),"home_row":right.map(|r|r.0),
                "main_present":a.is_some(),"home_present":b.is_some(),"agree":a==b}));
        }
    }
    Ok(Value::Array(facts))
}

pub(in crate::store::provider_accounts::home) fn save(
    home: &Path,
    header: &Value,
    main: &Rows,
    there: &Rows,
) -> Result<PathBuf> {
    let (a, left) = project(main)?;
    let (b, right) = project(there)?;
    // An omission is safe only if the authoritative result still carries
    // that exact evidence. A differing return keeps Home verbatim.
    let joined = match header["keep"].as_str() {
        Some("main") => Some(Tables::join(main.clone(), Some(there), &())?),
        Some("home") => Some(Tables::join(there.clone(), Some(main), &())?),
        None => None,
        _ => bail!("unknown registry choice"),
    };
    let retained = joined.as_ref().map(project).transpose()?;
    let facts = omissions(
        &left,
        &right,
        retained.as_ref().map_or(&right, |(_, facts)| facts),
    )?;
    // The shared choice digest covers the unredacted rows. Do not copy it.
    let file = json!({"domain":Tables::NAME,"at_ms":header["at_ms"],"keep":header["keep"],"generation":header["generation"],
        "main":a,"home":b,"omissions":facts,"until_ms":i64::MAX});
    let directory = home.join("before-choices");
    if directory.try_exists()? {
        let meta = directory.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.permissions().mode() & 0o777 == 0o700,
            "registry copy directory is not private"
        );
    }
    let path = crate::store::ledger_place::write_copy(home, Tables::NAME, file.clone())?;
    ensure!(
        path.metadata()?.permissions().mode() & 0o777 == 0o600
            && fs::read(&path)? == serde_json::to_vec(&file)?,
        "registry copy verification failed"
    );
    Ok(path)
}
