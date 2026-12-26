//! Account journals in a single transaction of the registry Home. Callers keep
//! the placement guard through commit. No dispatch, cleanup or cross-store work
//! happens here. Receipt text never passes through a versioned Rust serializer.
use super::{Connection, CoreTx, Result, Tables, Value, bail, ensure, schema::Table};
use anyhow::Context as _;
use rusqlite::{OptionalExtension as _, params};
use serde_json::json;
use std::collections::BTreeMap;

mod capacity;
mod renewals;
mod stops;
#[cfg(test)]
mod tests;

type Tx<'a> = CoreTx<'a, Tables>;
type Row = Vec<Value>;

// A union by primary key must also satisfy the two independent SQLite
// constraints before settlement records an irrevocable decision.
pub(super) fn check_unique(table: &str, rows: &[Row]) -> Result<()> {
    let columns = match table {
        "provider_login_operations" => 3..4,
        "provider_grant_routes" => 1..3,
        _ => return Ok(()),
    };
    let mut seen = std::collections::BTreeSet::new();
    for row in rows {
        let key = row
            .get(columns.clone())
            .context("missing operation columns")?;
        ensure!(
            seen.insert(serde_json::to_string(key)?),
            "conflicting operation keys in {table}"
        );
    }
    Ok(())
}

pub(super) fn registry(db: &Connection, owner: &str) -> Result<Option<(i64, String)>> {
    Ok(db
        .query_row(
            "SELECT revision,value FROM core_account_registry_rows WHERE owner_user_id=?",
            [owner],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

pub(super) fn save_registry(tx: &Tx<'_>, owner: &str, expected: i64, value: &str) -> Result<()> {
    let revision = expected
        .checked_add(1)
        .context("registry revision exhausted")?;
    ensure!(
        document(value)?["revision"] == revision,
        "inconsistent registry revision"
    );
    ensure!(
        tx.execute(
            "UPDATE core_account_registry_rows
        SET revision=?,value=?
        WHERE owner_user_id=? AND revision=?",
            params![revision, value, owner, expected]
        )? == 1,
        "registry changed"
    );
    Ok(())
}

pub(super) fn operation(
    db: &Connection,
    owner: &str,
    id: &str,
) -> Result<Option<(String, String)>> {
    Ok(db
        .query_row(
            "SELECT request_hash,result FROM core_account_registry_provider_account_operations
        WHERE owner_user_id=? AND operation_id=?",
            [owner, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

pub(super) fn insert(tx: &Tx<'_>, owner: &str, id: &str, hash: &str, result: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO core_account_registry_provider_account_operations
        (owner_user_id,operation_id,request_hash,result) VALUES(?,?,?,?)",
        [owner, id, hash, result],
    )?;
    Ok(())
}

pub(super) fn replace(
    tx: &Tx<'_>,
    owner: &str,
    id: &str,
    before: &str,
    result: &str,
) -> Result<()> {
    ensure!(
        tx.execute(
            "UPDATE core_account_registry_provider_account_operations
        SET result=?
        WHERE owner_user_id=? AND operation_id=? AND result=?",
            [result, owner, id, before]
        )? == 1,
        "operation changed"
    );
    Ok(())
}

pub(super) fn confirm_retirement(tx: &Tx<'_>, owner: &str, slot: &str, hash: &str) -> Result<()> {
    ensure!(
        slot.starts_with("browser-retire:")
            && tx.execute(
                "DELETE FROM core_account_registry_provider_account_operations
        WHERE owner_user_id=? AND operation_id=? AND request_hash=?",
                [owner, slot, hash]
            )? == 1,
        "retirement slot changed"
    );
    Ok(())
}

struct Request<'a> {
    owner: &'a str,
    id: &'a str,
    hash: &'a str,
}

impl Request<'_> {
    fn prior(&self, row: Option<(String, String)>) -> Result<Option<String>> {
        let Some((hash, value)) = row else {
            return Ok(None);
        };
        ensure!(hash == self.hash, "operation reused");
        Ok(Some(value))
    }

    fn grant(&self, db: &Connection) -> Result<Option<String>> {
        self.prior(
            db.query_row(
                "SELECT request_hash,value FROM core_account_registry_provider_account_grants
            WHERE owner_user_id=? AND operation_id=?",
                [self.owner, self.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?,
        )
    }

    // Cancellation retains the receipt and makes a late commit a replay.
    fn resolve_grant(
        &self,
        tx: &Tx<'_>,
        intent: &super::super::grants::Receipt,
        generation: Option<u64>,
    ) -> Result<String> {
        use super::super::grants::{Phase, Receipt};
        ensure!(
            intent.operation_id == self.id
                && intent.phase == Phase::Prepared
                && generation.is_none_or(|n| intent.expected_generation.checked_add(1) == Some(n)),
            "grant_receipt_mismatch"
        );
        let raw = self.grant(tx)?.context("missing grant")?;
        let receipt: Receipt =
            serde_json::from_str(&raw).map_err(|error| invalid("grant", &error))?;
        let mut prepared = receipt.clone();
        prepared.phase = Phase::Prepared;
        ensure!(&prepared == intent, "grant_receipt_mismatch");
        if receipt.phase != Phase::Prepared {
            return Ok(raw);
        }
        let mut value = document(&raw)?;
        let current = capacity::grant_current(tx, self.owner, &receipt)?;
        value["phase"] = if let Some(generation) = generation.filter(|_| current) {
            tx.execute(
                "INSERT INTO core_account_registry_provider_grant_routes
                (commitment,owner_user_id,operation_id) VALUES(?,?,?)",
                [&receipt.commitment()?, self.owner, self.id],
            )?;
            json!({"state":"committed","generation":generation})
        } else {
            json!({"state":"cancelled"})
        };
        let result = value.to_string();
        ensure!(
            tx.execute(
                "UPDATE core_account_registry_provider_account_grants
            SET value=?
            WHERE owner_user_id=? AND operation_id=? AND value=?",
                [&result, self.owner, self.id, &raw]
            )? == 1,
            "grant changed"
        );
        Ok(result)
    }

    // Only a newly inserted claim may ever be handed to dispatch, after
    // commit. A retry returns the original bytes without allocating a number.
    fn reserve_native(
        &self,
        tx: &Tx<'_>,
        binding: &capacity::Binding<'_>,
        machine: &str,
        request_id: &str,
        raw: &str,
    ) -> Result<(String, bool)> {
        let old = tx
            .query_row(
                "SELECT request_hash,value FROM core_account_registry_provider_login_operations
            WHERE owner_user_id=? AND operation_id=?",
                [self.owner, self.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some(value) = self.prior(old)? {
            return Ok((value, false));
        }
        let mut value = document(raw)?;
        ensure!(
            self.owner == binding.owner
                && binding.login_available(tx)?
                && value["input"]["account_id"] == binding.account
                && value["input"]["machine_id"] == machine
                && value["request_id"] == request_id,
            "login unavailable"
        );
        let next = capacity::generation(tx, self.owner, binding.account, machine)?
            .checked_add(1)
            .context("generation exhausted")?;
        // The generation belongs to the first committed reservation. A caller
        // need not predict how many other reservations committed ahead of it.
        value["native_generation"] = next.into();
        let raw = value.to_string();
        tx.execute(
            "INSERT INTO core_account_registry_provider_native_generations
            (owner_user_id,account_id,machine_id,generation) VALUES(?,?,?,?)
            ON CONFLICT(owner_user_id,account_id,machine_id)
            DO UPDATE SET generation=excluded.generation",
            params![self.owner, binding.account, machine, next],
        )?;
        tx.execute(
            "INSERT INTO core_account_registry_provider_login_operations
            (owner_user_id,operation_id,request_hash,request_id,value) VALUES(?,?,?,?,?)",
            [self.owner, self.id, self.hash, request_id, &raw],
        )?;
        Ok((raw, true))
    }
}

// Serde's display text may contain the original value of a field.
fn invalid(kind: &str, error: &serde_json::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "invalid {kind} ({:?} at line {}, column {})",
        error.classify(),
        error.line(),
        error.column()
    )
}

fn document(raw: &str) -> Result<Value> {
    let value: Value =
        serde_json::from_str(raw).map_err(|error| invalid("account evidence", &error))?;
    ensure!(value.is_object(), "invalid account evidence");
    Ok(value)
}

// Settlement compares projections only when the bytes differ. Reuse the
// complete original text whenever a single side already has all the proof.
fn merge_text(table: &str, a: &str, b: &str) -> Result<String> {
    let left = document(a)?;
    let right = document(b)?;
    let mut out = left.clone();
    let mut other = right.clone();
    match table {
        "provider_account_grants" => {
            if out["phase"]["state"] == "prepared"
                && matches!(
                    other["phase"]["state"].as_str(),
                    Some("cancelled" | "committed")
                )
            {
                out["phase"] = other["phase"].clone();
            }
            if other["phase"]["state"] == "prepared"
                && matches!(
                    out["phase"]["state"].as_str(),
                    Some("cancelled" | "committed")
                )
            {
                other["phase"] = out["phase"].clone();
            }
        }
        "provider_login_operations" => {
            flag(&mut out, &mut other, "cancel_requested")?;
            // The first identity bind can advance this same login's admission.
            let key = "dispatch_registry_revision";
            if out[key] != other[key] {
                if out[key].is_null() || other[key].is_null() {
                    added(&mut out, &mut other, key)?;
                } else {
                    let left = out[key].as_i64().context("invalid login revision")?;
                    let right = other[key].as_i64().context("invalid login revision")?;
                    out[key] = left.max(right).into();
                    other[key] = out[key].clone();
                }
            }
            for key in [
                "dispatch_rejection",
                "dispatch_recipient_fingerprint",
                "native_completion",
                "native_logout",
                "native_binding_revision",
                "vault_generation",
            ] {
                added(&mut out, &mut other, key)?;
            }
            ensure!(
                out["dispatch_rejection"].is_null()
                    || (out["native_completion"].is_null() && out["vault_generation"].is_null()),
                "login outcome conflict"
            );
        }
        "provider_account_operations" => {
            revocation(&mut out, &mut other)?;
        }
        "provider_account_stops" => added(&mut out, &mut other, "tree_exit")?,
        "provider_account_agent_stops" => {
            if out["kind"] == "current" && other["kind"] == "current" {
                added(&mut out["evidence"], &mut other["evidence"], "tree_exit")?;
            } else {
                for (current, retired, raw) in [(&left, &right, b), (&right, &left, a)] {
                    let exit = &retired["exit"];
                    if current["kind"] == "current"
                        && retired["kind"] == "retired"
                        && exit["tree_exited"] == true
                        && exit["stops_settled"] == true
                        && exit["admission_released"] == true
                    {
                        return Ok(raw.to_owned());
                    }
                }
            }
        }
        _ => bail!("different immutable journal rows"),
    }
    ensure!(out == other, "different immutable account evidence");
    Ok(if out == left {
        a.to_owned()
    } else if out == right {
        b.to_owned()
    } else {
        out.to_string()
    })
}

fn revocation(out: &mut Value, other: &mut Value) -> Result<()> {
    flag(out, other, "revocation_completed")?;
    added(out, other, "portable_wipe")?;
    for key in [
        "remote_wipes",
        "local_wipes",
        "login_stops",
        "browser_revocations",
        "account_removals",
        "portable_remote_wipes",
    ] {
        if out[key] == other[key] {
            continue;
        }
        let mut all = BTreeMap::new();
        for source in [&*out, &*other] {
            if let Some(map) = source.get(key) {
                for (id, v) in map.as_object().context("invalid revocation evidence")? {
                    ensure!(
                        all.insert(id, v).is_none_or(|old| old == v),
                        "revocation evidence conflict"
                    );
                }
            }
        }
        let merged = json!(all);
        out[key] = merged.clone();
        other[key] = merged;
    }
    if out["revocation"]["sessions"] != other["revocation"]["sessions"] {
        let sessions = targets(
            &out["revocation"]["sessions"],
            &other["revocation"]["sessions"],
        )?;
        out["revocation"]["sessions"] = sessions.clone();
        other["revocation"]["sessions"] = sessions;
    }
    Ok(())
}

fn flag(a: &mut Value, b: &mut Value, key: &str) -> Result<()> {
    if a[key] != b[key] {
        for v in [&a[key], &b[key]] {
            ensure!(v.is_boolean() || v.is_null(), "invalid account flag");
        }
        let yes = a[key] == true || b[key] == true;
        a[key] = yes.into();
        b[key] = yes.into();
    }
    Ok(())
}

fn added(a: &mut Value, b: &mut Value, key: &str) -> Result<()> {
    if a[key] == b[key] {
        return Ok(());
    }
    ensure!(
        a[key].is_null() || b[key].is_null(),
        "different account evidence"
    );
    if a[key].is_null() {
        a[key] = b[key].clone();
    } else {
        b[key] = a[key].clone();
    }
    Ok(())
}

// Only an unknown target can be replaced by a discovery. Never combine two
// incompatible lists of real agents, or treat an unknown as a stopped agent.
fn targets(a: &Value, b: &Value) -> Result<Value> {
    fn by_session(value: &Value) -> Result<BTreeMap<&str, &Value>> {
        let mut map = BTreeMap::new();
        for t in value.as_array().context("invalid session targets")? {
            let id = t["session_id"].as_str().context("invalid session")?;
            ensure!(map.insert(id, t).is_none(), "repeated session target");
        }
        Ok(map)
    }
    let mut left = by_session(a)?;
    let right = by_session(b)?;
    let unknown = |v: &Value| v["agent_nos"] == json!([i32::MAX]);
    // Discovery can find no agents of this account on the session. Only
    // the unresolved placeholder may then disappear.
    for (id, old) in by_session(a)? {
        if !right.contains_key(id) {
            ensure!(unknown(old), "missing captured session");
            left.remove(id);
        }
    }
    for (id, target) in right {
        let Some(old) = left.get(id) else {
            ensure!(unknown(target), "missing captured session");
            continue;
        };
        if *old != target {
            ensure!(unknown(old) != unknown(target), "incompatible agent scopes");
            if unknown(old) {
                left.insert(id, target);
            }
        }
    }
    Ok(json!(left.into_values().collect::<Vec<_>>()))
}

fn number(row: &[Value], index: usize) -> Result<i64> {
    row[index].as_i64().context("invalid renewal watermark")
}

fn renewal(a: &mut Row, b: &Row) -> Result<()> {
    let same = a[3] == b[3];
    let newer = number(b, 3)? > number(a, 3)? || (same && number(b, 6)? > number(a, 6)?);
    let (chosen, old) = if newer { (b, &*a) } else { (&*a, b) };
    let mut merged = chosen.clone();
    for i in [9, 10] {
        merged[i] = number(a, i)?.max(number(b, i)?).into();
    }
    if same {
        ensure!(a[4] == b[4], "different renewal requests");
        merged[8] = number(a, 8)?.max(number(b, 8)?).into();
    }
    if number(&merged, 9)? > number(&merged, 3)?
        || number(&merged, 8)? >= number(&merged, 6)?
        || (same && chosen[6] == old[6] && old[7] == 0)
    {
        merged[7] = 0.into();
    }
    *a = merged;
    Ok(())
}

// A confirmed slot can reappear from an older Main. Keeping the original
// operation ID makes a later confirmation a retry of that same retirement.
// A new claim at a later profile revision supersedes the earlier slot.
fn retirement_revision(row: &[Value]) -> Result<u64> {
    let result = document(row[3].as_str().context("invalid retirement receipt")?)?;
    let claim = &result["retirement"];
    ensure!(
        row[2].is_string() && claim["operation_id"] == row[2],
        "retirement claim changed"
    );
    claim["before_revision"]
        .as_u64()
        .context("invalid retirement revision")
}

pub(super) fn merge(table: &Table, a: &mut Row, b: &Row) -> Result<()> {
    if table.name == "provider_native_login_renewals" {
        return renewal(a, b);
    }
    if table.name == "provider_account_operations"
        && a[1]
            .as_str()
            .is_some_and(|slot| slot.starts_with("browser-retire:"))
        && a[2] != b[2]
    {
        let old = retirement_revision(a)?;
        let new = retirement_revision(b)?;
        ensure!(new != old, "conflicting retirement claims at one revision");
        if new > old {
            a.clone_from(b);
        }
        return Ok(());
    }
    let last = a.len() - 1;
    ensure!(a[..last] == b[..last], "request identity differs");
    a[last] = merge_text(
        table.name,
        a[last].as_str().context("invalid journal text")?,
        b[last].as_str().context("invalid journal text")?,
    )?
    .into();
    Ok(())
}

// Evidence for one target only. This is never authority to finish the
// revocation: grants, wipes and the other targets have separate proof.
fn stopped(
    db: &Connection,
    owner: &str,
    id: &str,
    account: &str,
    target: &super::super::revocation::SessionTarget,
) -> Result<bool> {
    use super::super::revocation::{
        agent_stops::{AgentStop, current_evidence},
        stops::Evidence,
    };
    let session = target.session_id.as_str();
    if target.agent_nos.is_empty() {
        return Ok(false);
    }
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM core_account_registry_provider_account_stops
         WHERE owner_user_id=? AND operation_id=? AND session_id=?",
            [owner, id, session],
            |row| row.get(0),
        )
        .optional()?;
    let legacy = raw
        .as_deref()
        .map(serde_json::from_str::<Evidence>)
        .transpose()
        .map_err(|error| invalid("session stop", &error))?;
    for &agent in &target.agent_nos {
        if agent == 0 || agent >= i32::MAX.cast_unsigned() {
            return Ok(false);
        }
        let raw: Option<String> = db
            .query_row(
                "SELECT value FROM core_account_registry_provider_account_agent_stops
             WHERE owner_user_id=? AND operation_id=? AND session_id=? AND agent_no=?",
                params![owner, id, session, agent],
                |row| row.get(0),
            )
            .optional()?;
        let stop = raw
            .as_deref()
            .map(serde_json::from_str::<AgentStop>)
            .transpose()
            .map_err(|error| invalid("agent stop", &error))?;
        let fallback = legacy.as_ref().filter(|_| agent == 1);
        let evidence = match &stop {
            Some(v) if v.retired() => continue,
            Some(AgentStop::Current { evidence }) => Some(current_evidence(evidence, fallback)),
            Some(AgentStop::Retired { .. }) => None,
            None => fallback,
        };
        if !evidence.is_some_and(|e| {
            e.account_id.as_str() == account
                && e.session_id == session
                && target.machine_id.as_ref() == Some(&e.machine_id)
                && e.require_tree_exit().is_ok()
                && e.tree_exit
                    .as_ref()
                    .is_some_and(|tree| tree.request.agent_no.unwrap_or(1) == agent)
        }) {
            return Ok(false);
        }
    }
    Ok(true)
}

// Both parts borrow this operation's connection. Neither opens a second
// ledger transaction or consults an older registry snapshot.
impl super::identity::Operations for Tables {
    fn registry(db: &Connection, owner: &str) -> Result<Option<(i64, String)>> {
        registry(db, owner)
    }
}

impl super::browser::Operations for Tables {
    fn open_registry(tx: &Tx<'_>, owner: &str) -> Result<()> {
        let empty = serde_json::to_string(&super::super::Registry::default())?;
        tx.execute(
            "INSERT INTO core_account_registry_rows(owner_user_id, revision, value)
             VALUES (?, 0, ?) ON CONFLICT(owner_user_id) DO NOTHING",
            [owner, &empty],
        )?;
        Ok(())
    }

    fn registry(tx: &Tx<'_>, owner: &str) -> Result<Option<(i64, String)>> {
        registry(tx, owner)
    }

    fn save_registry(tx: &Tx<'_>, owner: &str, expected: i64, value: &str) -> Result<()> {
        save_registry(tx, owner, expected, value)
    }

    fn operation(tx: &Tx<'_>, owner: &str, id: &str) -> Result<Option<(String, String)>> {
        operation(tx, owner, id)
    }

    fn insert(tx: &Tx<'_>, owner: &str, id: &str, hash: &str, result: &str) -> Result<()> {
        insert(tx, owner, id, hash, result)
    }

    fn replace(tx: &Tx<'_>, owner: &str, id: &str, before: &str, result: &str) -> Result<()> {
        replace(tx, owner, id, before, result)
    }

    fn confirm_retirement(tx: &Tx<'_>, owner: &str, slot: &str, hash: &str) -> Result<()> {
        confirm_retirement(tx, owner, slot, hash)
    }
}

// A route is a locator, never an admission. A dangling, cancelled or rebound
// receipt cannot direct the caller to another owner.
fn grant_route(db: &Connection, commitment: &str) -> Result<Option<(String, String)>> {
    use super::super::grants::{Phase, Receipt};
    let row = db
        .query_row(
            "SELECT r.owner_user_id,r.operation_id,g.value
        FROM core_account_registry_provider_grant_routes r
        LEFT JOIN core_account_registry_provider_account_grants g
          ON g.owner_user_id=r.owner_user_id AND g.operation_id=r.operation_id
        WHERE r.commitment=?",
            [commitment],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((owner, id, raw)) = row else {
        return Ok(None);
    };
    let receipt: Receipt = serde_json::from_str(&raw).map_err(|e| invalid("grant", &e))?;
    ensure!(
        !owner.is_empty()
            && !id.is_empty()
            && receipt.operation_id == id
            && matches!(receipt.phase, Phase::Committed{generation} if receipt.expected_generation.checked_add(1)==Some(generation))
            && receipt.commitment()? == commitment,
        "invalid grant route"
    );
    Ok(Some((owner, id)))
}
