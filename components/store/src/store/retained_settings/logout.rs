//! The retained owner has no authority to resolve an interrupted logout.
//! Validate each original record before choosing a revision or replacing Main.
use super::{LOGOUT, Result, Rows, ensure};
use crate::account_controls::LogoutTargetState;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const UNKNOWN: &str = "logout evidence unavailable";

// Keep the storage boundary independent of the account service. Deserialize
// directly from text so duplicate fields cannot conceal an earlier state.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    operation_id: String,
    owner_user_id: String,
    provider_id: String,
    revision: i64,
    requested_at_ms: i64,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    machine_id: String,
    login_operation: String,
    login_request_id: String,
    recipient_fingerprint: String,
    generation: u64,
    state: LogoutTargetState,
    #[serde(default)]
    dispatched: bool,
    operation_id: Option<String>,
    credential_cleared: Option<bool>,
    #[serde(rename = "history_retained")]
    _history_retained: Option<bool>,
    #[serde(rename = "detail")]
    _detail: Option<String>,
    updated_at_ms: i64,
}

fn valid(text: &str) -> bool {
    !text.trim().is_empty()
}

fn parse(text: &str) -> Result<Record> {
    let Ok(record) = serde_json::from_str::<Record>(text) else {
        anyhow::bail!(UNKNOWN)
    };
    ensure!(
        record.revision > 0
            && record.requested_at_ms >= 0
            && valid(&record.operation_id)
            && valid(&record.owner_user_id)
            && valid(&record.provider_id),
        UNKNOWN
    );
    let mut seen = BTreeSet::new();
    for t in &record.targets {
        ensure!(
            valid(&t.machine_id)
                && valid(&t.login_operation)
                && valid(&t.login_request_id)
                && valid(&t.recipient_fingerprint)
                && t.generation > 0
                && t.updated_at_ms >= 0
                && t.operation_id.as_deref().is_none_or(valid)
                && seen.insert((&t.machine_id, t.generation)),
            UNKNOWN
        );
        match t.state {
            LogoutTargetState::Cancelled => ensure!(!t.dispatched, UNKNOWN),
            LogoutTargetState::SignedOut => ensure!(t.credential_cleared != Some(false), UNKNOWN),
            _ => {}
        }
    }
    Ok(record)
}

pub(super) fn readable(text: &str) -> Result<()> {
    parse(text).map(|_| ())
}

fn closed(rows: &Rows) -> Result<BTreeMap<&str, Record>> {
    let mut out = BTreeMap::new();
    for (name, text, _, _) in rows {
        let Some(account) = name.strip_prefix(LOGOUT) else {
            continue;
        };
        let record = parse(text)?;
        ensure!(
            record.targets.iter().all(|t| matches!(
                t.state,
                LogoutTargetState::SignedOut
                    | LogoutTargetState::Failed
                    | LogoutTargetState::Cancelled
            )),
            "logout unresolved"
        );
        ensure!(
            valid(account) && out.insert(account, record).is_none(),
            UNKNOWN
        );
    }
    Ok(out)
}

pub(super) fn check(rows: &Rows, other: Option<&Rows>) -> Result<()> {
    let first = closed(rows)?;
    if let Some(other) = other {
        for (account, b) in closed(other)? {
            let Some(a) = first.get(account) else {
                continue;
            };
            ensure!(
                a.owner_user_id == b.owner_user_id && a.provider_id == b.provider_id,
                UNKNOWN
            );
            if a.revision == b.revision {
                ensure!(
                    a.operation_id == b.operation_id
                        && a.targets.len() == b.targets.len()
                        && a.targets
                            .iter()
                            .all(|t| b.targets.iter().any(|u| t.machine_id == u.machine_id
                                && t.generation == u.generation
                                && t.state == u.state
                                && t.operation_id == u.operation_id
                                && t.login_operation == u.login_operation
                                && t.login_request_id == u.login_request_id
                                && t.recipient_fingerprint == u.recipient_fingerprint)),
                    UNKNOWN
                );
            }
        }
    }
    Ok(())
}

// Handback replaces Main wholesale, unlike a Keep choice which joins rows.
pub(super) fn check_return(home: &Rows, main: &Rows) -> Result<()> {
    check(home, Some(main))?;
    let incoming = closed(home)?;
    for (account, old) in closed(main)? {
        ensure!(
            incoming
                .get(account)
                .is_some_and(|r| r.revision >= old.revision),
            UNKNOWN
        );
    }
    Ok(())
}
