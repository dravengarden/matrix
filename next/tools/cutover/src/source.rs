//! Read only frozen, standalone SQLite backups. SQL columns and settings
//! correspond to migrations/sqlite and components/store at 08983a66b5.
use crate::{Export, Target};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, Params, types::ValueRef};
use serde_json::{Map, Value, json};
use std::path::Path;

fn open(path: &Path) -> Result<Connection> {
    ensure!(path.symlink_metadata()?.is_file(), "regular copy required");
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        ensure!(!Path::new(&side).try_exists()?, "use a consolidated backup");
    }
    // immutable avoids creating shared memory even for a WAL-mode backup.
    let mut uri = String::from("file:");
    for b in path.canonicalize()?.as_os_str().as_encoded_bytes() {
        uri.push_str(&format!("%{b:02X}"));
    }
    let db = Connection::open_with_flags(
        uri + "?mode=ro&immutable=1",
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN")?;
    ensure!(
        db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? == "ok",
        "damaged copy"
    );
    Ok(db)
}

/// In the order of the receipt's own fields.
#[derive(serde::Serialize)]
struct Identity {
    authority: Value,
    subject: Value,
    tenant: Value,
}

// A projection, never SELECT * or a serialized login, identity or registry.
fn rows(db: &Connection, sql: &str, args: impl Params) -> Result<Vec<Value>> {
    let mut stmt = db.prepare(sql)?;
    let names: Vec<_> = stmt.column_names().map(str::to_owned).collect();
    let mut query = stmt.query(args)?;
    let mut out = vec![];
    while let Some(row) = query.next()? {
        let mut fields = Map::new();
        for (i, key) in names.iter().enumerate() {
            let v = match row.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => n.into(),
                ValueRef::Text(t) => std::str::from_utf8(t)?.into(),
                _ => anyhow::bail!("unexpected storage type"),
            };
            fields.insert(key.clone(), v);
        }
        out.push(Value::Object(fields));
    }
    Ok(out)
}

fn session(db: &Connection, row: &mut Value) -> Result<()> {
    let id = row["id"].as_str().unwrap_or_default().to_owned();
    ensure!(!id.is_empty(), "missing session ID");
    ensure!(rows(db,"SELECT key FROM settings WHERE key IN ('session_ledger:session:'||?1,'transcript_ledger:session:'||?1)",[&id])?.is_empty(),"session or transcript moved");
    row["open_input"]=rows(db,"SELECT seq,json_extract(payload,'$.update.content.text') AS text
 FROM events WHERE session_id=?1 AND json_extract(payload,'$.update.sessionUpdate')='user_message_chunk'
 AND seq>coalesce((SELECT max(seq) FROM events WHERE session_id=?1 AND json_extract(payload,'$.kind')='turn_end'),-1) ORDER BY seq",[&id])?.into();
    row["dispatch_evidence"]=rows(db,"SELECT cmid,dispatched_at_ms,dispatch_seq,undelivered_retired FROM prompt_dispatches WHERE session_id=? ORDER BY dispatch_seq,cmid",[&id])?.into();
    for name in ["queue", "drafts"] {
        let items: Vec<Value> = serde_json::from_str(row[name].as_str().unwrap_or_default())?;
        for item in &items {
            ensure!(
                item["id"].is_string() && (item["text"].is_string() || item["content"].is_array()),
                "unreadable pending item"
            );
        }
        row[name] = items.into();
    }
    let mut settings = Map::new();
    for key in [
        "in_flight_prompts",
        "delivery_hold",
        "steer_reservations",
        "resource_wait",
        "pending_undelivered_notices",
        "stop_asked",
        "owner_turn_lost",
        "failure_hold",
        "queue_paused",
        "pause_reason",
        "timer_restart",
        "turn_budget",
        "hibernated",
    ] {
        let vals = rows(
            db,
            "SELECT value FROM settings WHERE key=?",
            [format!("session_{key}:{id}")],
        )?;
        if let Some(v) = vals.first() {
            let data: Value = serde_json::from_str(v["value"].as_str().unwrap_or_default())?;
            if key == "in_flight_prompts" {
                if data.is_null() {
                    continue;
                }
                let prompts = data
                    .as_array()
                    .or_else(|| data["prompts"].as_array())
                    .ok_or_else(|| anyhow::anyhow!("bad flight record"))?;
                for p in prompts {
                    ensure!(
                        p["command_id"].is_string()
                            && p["prompt"]["content"].is_array()
                            && (p["prompt"]["session_id"].is_null()
                                || p["prompt"]["session_id"] == id),
                        "damaged flight"
                    );
                }
                settings.insert(key.into(), Value::Array(prompts.clone()));
            } else if !data.is_null() {
                settings.insert(key.into(), data);
            }
        }
    }
    row["settings"] = settings.into();
    row["wakeups"] = rows(
        db,
        "SELECT fire_at_ms,prompt FROM scheduled_wakeups WHERE session_id=?",
        [&id],
    )?
    .into();
    row["approvals"]=rows(db,"SELECT approval_id,state,summary,policy_apply_state,deferred_dispatch_state FROM managed_call_approvals WHERE parent_session_id=? AND (state IN ('waiting','decided') OR policy_apply_state='pending' OR deferred_dispatch_state='pending') ORDER BY approval_id",[&id])?.into();
    Ok(())
}

pub fn read(main: &Path, ledger: &Path, target: Target) -> Result<Export> {
    let db = open(main)?;
    let actors = open(ledger)?;
    let Target {
        owner,
        account,
        machine,
        ..
    } = &target;
    ensure!(rows(&db,"SELECT operation_id FROM agent_api_operations WHERE owner_user_id='matrix.moved' AND operation_id IN ('holds','account_registry') AND request_hash NOT LIKE 'main:%'",[])?.is_empty(),"moved or ambiguous domain");
    for table in ["core_holds_moved", "core_account_registry_moved"] {
        if !rows(
            &actors,
            "SELECT name FROM sqlite_schema WHERE name=?",
            [table],
        )?
        .is_empty()
        {
            ensure!(
                rows(&actors, &format!("SELECT singleton FROM {table}"), [])?.is_empty(),
                "ledger owns domain"
            );
        }
    }
    let registry = rows(
        &db,
        "SELECT r.revision,json_extract(a.value,'$.provider_id') provider,json_extract(a.value,'$.enabled') enabled,coalesce(json_extract(a.value,'$.revoking'),0) revoking,json_extract(a.value,'$.admission_revision') admission_revision,json_extract(a.value,'$.portable_credentials') portable FROM provider_account_registries r,json_each(r.value,'$.accounts') a WHERE owner_user_id=? AND json_extract(a.value,'$.id')=?",
        [owner, account],
    )?;
    ensure!(registry.len() == 1, "expected one named account");
    let registry = registry.into_iter().next().unwrap();
    let provider = registry["provider"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("missing provider"))?;
    let metadata = rows(
        &db,
        "SELECT custody,credential_lifecycle FROM account_metadata WHERE owner_user_id=? AND account_id=?",
        [owner, account],
    )?;
    let controls = rows(
        &db,
        "SELECT owner_user_id,provider_id,state,reason,until_ms,revision,updated_at_ms FROM provider_account_controls WHERE account_id=?",
        [account],
    )?;
    for c in &controls {
        ensure!(
            c["owner_user_id"] == *owner && c["provider_id"] == provider,
            "control scope mismatch"
        );
    }
    let fences = rows(
        &db,
        "SELECT machine_id,action,state,operation_id,updated_at_ms FROM provider_account_fences WHERE account_id=? ORDER BY machine_id",
        [account],
    )?;
    let revocations = rows(
        &db,
        "SELECT operation_id FROM provider_account_operations
         WHERE owner_user_id=? AND json_extract(result,'$.account_id')=?
         AND json_extract(result,'$.revocation') IS NOT NULL
         AND json_extract(result,'$.revocation_completed') IS NOT 1 ORDER BY operation_id",
        [owner, account],
    )?;
    let mut stops = rows(
        &db,
        "SELECT operation_id,session_id,NULL AS agent_no,
                json_extract(value,'$.machine_id') machine_id,
                json_extract(value,'$.tree_exit') IS NOT NULL AS exit_recorded
         FROM provider_account_stops WHERE owner_user_id=? AND json_extract(value,'$.account_id')=?
         ORDER BY operation_id, session_id",
        [owner, account],
    )?;
    // Retired agents can only be attributed through the owning operation.
    stops.extend(rows(
        &db,
        "SELECT operation_id,session_id,agent_no,
                json_extract(value,'$.evidence.machine_id') machine_id,
                CASE json_extract(value,'$.kind')
                  WHEN 'current' THEN json_extract(value,'$.evidence.tree_exit') IS NOT NULL
                  WHEN 'retired' THEN json_extract(value,'$.exit.tree_exited') IS 1
                    AND json_extract(value,'$.exit.stops_settled') IS 1
                    AND json_extract(value,'$.exit.admission_released') IS 1
                  ELSE 0 END AS exit_recorded
         FROM provider_account_agent_stops LEFT JOIN provider_account_operations
         USING(owner_user_id,operation_id)
         WHERE owner_user_id=?1 AND (json_extract(result,'$.account_id')=?2
            OR json_extract(value,'$.evidence.account_id')=?2)
         ORDER BY operation_id,session_id,agent_no",
        [owner, account],
    )?);
    let resets = rows(
        &db,
        "SELECT fire_at_ms,next_attempt_at_ms,attempt_count FROM provider_account_reset_schedules WHERE owner_id=? AND account_id=?",
        [owner, account],
    )?;
    let generations = rows(
        &db,
        "SELECT machine_id,generation FROM provider_native_generations WHERE owner_user_id=? AND account_id=? ORDER BY machine_id",
        [owner, account],
    )?;
    ensure!(rows(&db,"SELECT request_id FROM provider_login_operations WHERE owner_user_id=? AND json_extract(value,'$.input.account_id')=? AND
 (json_extract(value,'$.request_id') IS NOT request_id OR json_extract(value,'$.provider_id') IS NOT ? OR
 (json_extract(value,'$.native_completion') IS NOT NULL AND (
 json_extract(value,'$.native_completion.profile.account_id') IS NOT json_extract(value,'$.input.account_id') OR
 json_extract(value,'$.native_completion.profile.request_id') IS NOT request_id OR
 json_extract(value,'$.native_completion.profile.method') IS NOT json_extract(value,'$.input.method') OR
 json_extract(value,'$.native_completion.profile.provider_id') IS NOT json_extract(value,'$.provider_id') OR
 json_extract(value,'$.native_completion.machine_id') IS NOT json_extract(value,'$.input.machine_id') OR
 coalesce(json_extract(value,'$.native_completion.profile.generation'),0)<=0)))",
 rusqlite::params![owner,account,provider])?.is_empty(),"native receipt mismatch");
    let mut logins = rows(
        &db,
        "SELECT request_id,json_extract(value,'$.input.machine_id') machine_id,json_extract(value,'$.input.method') method,json_extract(value,'$.native_generation') requested_generation,json_extract(value,'$.native_completion.profile.generation') generation,json_extract(value,'$.native_completion.profile.provider_version') version,json_extract(value,'$.native_completion.profile.generation_digest') package,json_extract(value,'$.native_completion.profile.identity.authority') authority,json_extract(value,'$.native_completion.profile.identity.subject') subject,json_extract(value,'$.native_completion.profile.identity.tenant') tenant,json_extract(value,'$.native_logout') IS NOT NULL AS logout_recorded,json_extract(value,'$.cancel_requested') cancel_requested FROM provider_login_operations WHERE owner_user_id=? AND json_extract(value,'$.input.account_id')=? ORDER BY request_id",
        [owner, account],
    )?;
    for login in &mut logins {
        let login = login.as_object_mut().unwrap();
        let mut take = |key: &str| login.remove(key).unwrap_or_default();
        let who = Identity {
            authority: take("authority"),
            subject: take("subject"),
            tenant: take("tenant"),
        };
        // Only its digest leaves the copy, computed as the service does.
        let known = who.authority.is_string() && who.subject.is_string();
        let digest = known
            .then(|| serde_json::to_vec(&who).map(|bytes| crate::digest(&bytes)))
            .transpose()?;
        login.insert("identity".into(), digest.into());
    }
    let global = rows(
        &db,
        "SELECT json_extract(value,'$.reason') reason, json_extract(value,'$.state') state FROM settings WHERE key='session_ledger:hold' AND value<>'null'",
        [],
    )?;
    let mut sessions = rows(
        &db,
        "SELECT id,machine_id,owner_user_id,provider,status,provider_auth_generation,queue,drafts,deleted_at_ms,updated_at_ms FROM sessions WHERE provider_account_id=? ORDER BY id",
        [account],
    )?;
    // guard.sql reserves the empty actor for whole-Home restrictions.
    let mut lanes = vec![String::new(), format!("account:{provider}/{account}")];
    for s in &mut sessions {
        ensure!(
            s["provider"] == provider && s["owner_user_id"] == *owner,
            "session scope mismatch"
        );
        session(&db, s)?;
        let lane = format!("session:{}", s["id"].as_str().unwrap());
        ensure!(
            rows(
                &actors,
                "SELECT component FROM actor_components WHERE actor=?",
                [&lane]
            )?
            .is_empty(),
            "actor-owned session"
        );
        lanes.push(lane);
    }
    let mut guards = vec![];
    for lane in lanes {
        guards.push(json!({"lane":lane,
 "balances": rows(&actors,"SELECT source,used,at_ms,generation FROM guard_balances WHERE actor=? ORDER BY source",[&lane])?,
 "holds": rows(&actors,"SELECT source,reason,points,held_at_ms,until_ms,enforced FROM guard_holds WHERE actor=? ORDER BY source,reason",[&lane])?,
 "pending": rows(&actors,"SELECT effect,session FROM guard_prompts WHERE length(?1)>0 AND (account=?1 OR session=?1) ORDER BY effect",[&lane])?,
 "effects":rows(&actors,"SELECT effect_id,execution,outcome,may_have_sent FROM effects JOIN log USING(receipt) WHERE actor=? AND (charged IS NULL OR outcome='Unknown') ORDER BY effect_id",[&lane])?
 }));
    }
    let machine_sessions = rows(
        &db,
        "SELECT id,status FROM sessions WHERE machine_id=? ORDER BY id",
        [machine],
    )?;
    Ok(Export {
        version: 1,
        target,
        registry,
        global,
        metadata,
        controls,
        fences,
        stops,
        revocations,
        resets,
        generations,
        logins,
        sessions,
        guards,
        machine_sessions,
    })
}
