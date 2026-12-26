//! The rest of a session's state in the ledger, before a release writes it.
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};

use crate::{
    file_origin::has_table,
    session_binding,
    session_details::{self, COLUMNS, FROZEN, OBSERVED},
    session_rows::Tx,
};

/// An Antigravity session from the web, and what its purge asks about.
pub struct State<'a> {
    pub machine: &'a str,
    pub cwd: &'a str,
    /// Empty for a session that works in place.
    pub source: &'a str,
    pub native: &'a str,
}

/// # Errors
/// When the ledger has a state of the session already.
pub fn put(tx: &Tx<'_>, session: &str, state: &State<'_>) -> Result<()> {
    if !has_table(tx, "core_session_parts")? {
        tx.execute_batch(session_binding::rows::STEP)?;
        tx.execute_batch(session_details::rows::STEP)?;
    }
    for row in [
        "core_session_parts VALUES(?,'actor',1)",
        "core_session_workers VALUES(?,'e',1,NULL,NULL,NULL,'ended',1,'/',0)",
        "core_session_completions VALUES(?,0,'m',1,1)",
    ] {
        tx.execute(&format!("INSERT INTO {row}"), [session])?;
    }
    tx.execute(
        "INSERT INTO core_session_bindings(session_id,revision,agent_no,cwd) VALUES(?,1,1,?)",
        [session, state.cwd],
    )?;
    tx.execute(
        "INSERT INTO core_session_natives VALUES(?,?,1,1,NULL,NULL)",
        [session, state.native],
    )?;
    let field = |part: &str, key: &str, value: &Value| -> Result<()> {
        let row = "INSERT INTO core_session_details VALUES(?,?,?,?,NULL)";
        tx.execute(row, params![session, part, key, value.to_string()])?;
        Ok(())
    };
    for (part, names) in [
        ("frozen", FROZEN),
        ("column", COLUMNS),
        ("observed", OBSERVED),
    ] {
        for name in names {
            let value = match *name {
                "provider" => json!("antigravity"),
                "provider_account_id" => json!("account"),
                "machine_id" => json!(state.machine),
                "origin" => json!("web"),
                "workspace_source_path" => json!(state.source),
                _ => Value::Null,
            };
            field(part, name, &value)?;
        }
    }
    field(
        "agent",
        "1",
        &json!({"agent_no": 1, "state": "active", "exit_evidence": null}),
    )
}
