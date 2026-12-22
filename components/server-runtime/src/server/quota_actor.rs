//! Repeats the changes of the Controller's quota holds in the Provider Pack's
//! actor and reports whether its durable copy agrees (`chg-zvd8v2`,
//! req-a8k4mg). A restarted Controller takes the copy over. No dispatch waits
//! for it; an unavailable Pack only leaves changes unrepeated.
use super::home_admission_http::HomeAdmissionHttpService;
use super::provider_accounts::controls;
use crate::account_controls::quota_hold::{Change, Event, QuotaHolds};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

/// The Home Pack component that runs the quota hold Pack.
pub const COMPONENT: &str = "quota-hold";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActorHolds {
    account_id: String,
    holds: BTreeMap<String, i64>,
    account_wide_hold_until_ms: Option<i64>,
    /// The control revision the holds account for; zero while they catch up.
    revision: i64,
}

fn actor(account: &str) -> String {
    format!("quota:{account}")
}

async fn read(home: &HomeAdmissionHttpService, account: &str) -> Result<Option<(QuotaHolds, i64)>> {
    let Some(state) = home.local_state(&actor(account)).await? else {
        return Ok(None);
    };
    let state: ActorHolds = serde_json::from_value(state)?;
    anyhow::ensure!(state.account_id == account, "actor of another account");
    let holds = QuotaHolds {
        groups: state.holds,
        account_wide: state.account_wide_hold_until_ms,
    };
    Ok(Some((holds, state.revision)))
}

async fn held(home: &HomeAdmissionHttpService, account: &str) -> Result<Option<QuotaHolds>> {
    Ok(read(home, account).await?.map(|(holds, _)| holds))
}

async fn turn(home: &HomeAdmissionHttpService, account: &str, input: Value) -> Result<()> {
    let op_id = format!("quota-{:032x}", rand::random::<u128>());
    home.local_turn(&actor(account), &op_id, input).await
}

fn input(change: &Change) -> Value {
    let now_ms = change.now_ms;
    let mut input = match &change.event {
        Event::Refused { group, reset_ms } => {
            json!({"type": "refuse", "group": group, "nowMs": now_ms, "resetAtMs": reset_ms})
        }
        Event::Settled(settled) => json!({
            "type": "settle", "nowMs": now_ms,
            "settlements": settled.iter().map(|s| json!({
                "group": s.group, "exhausted": s.reset_ms.is_some(), "resetAtMs": s.reset_ms,
            })).collect::<Vec<_>>(),
        }),
        Event::Cleared => json!({"type": "clear"}),
    };
    input["revision"] = json!(change.revision);
    input
}

/// What the actor held after repeating one change.
#[derive(Debug, PartialEq, Eq)]
pub struct Repeated {
    pub agrees: bool,
    /// The actor had missed earlier changes and first took over their result.
    pub resynced: bool,
}

/// Repeat `change` in its account's actor.
pub async fn repeat(home: &HomeAdmissionHttpService, change: &Change) -> Result<Repeated> {
    let account = &change.account;
    let resynced = held(home, account).await?.as_ref() != Some(&change.before);
    if resynced {
        let state = ActorHolds {
            account_id: account.clone(),
            holds: change.before.groups.clone(),
            account_wide_hold_until_ms: change.before.account_wide,
            revision: 0,
        };
        turn(home, account, json!({"type": "restore", "state": state})).await?;
    }
    turn(home, account, input(change)).await?;
    Ok(Repeated {
        agrees: held(home, account).await?.as_ref() == Some(&change.after),
        resynced,
    })
}

/// Start repeating when the host's Home runs the quota hold Pack.
pub async fn start(
    state: &Arc<matrix_server_accounts::server::AccountsState>,
    home: &Arc<HomeAdmissionHttpService>,
) {
    if home.pack_component().await.as_deref() != Some(COMPONENT) {
        return;
    }
    let Some(mut changes) = controls::quota_changes(state) else {
        return;
    };
    // The durable limit names at most one group; the actor knows every hold.
    for account in controls::quota_accounts(state).await {
        let restored = match read(home, &account).await {
            Ok(Some((holds, revision))) => {
                controls::restore_quota_holds(state, &account, holds, revision)
            }
            Ok(None) => false,
            Err(error) => {
                tracing::info!(account, %error, "quota hold actor unreadable");
                false
            }
        };
        tracing::info!(account, restored, "quota holds read from their actor");
    }
    // The Home's owner decides when its writer closes.
    let home = Arc::downgrade(home);
    tokio::spawn(async move {
        while let Some(change) = changes.recv().await {
            let Some(home) = home.upgrade() else { return };
            let account = change.account.as_str();
            match repeat(&home, &change).await {
                Ok(repeated) => tracing::info!(
                    account,
                    agrees = repeated.agrees,
                    resynced = repeated.resynced,
                    event = ?change.event,
                    "quota hold actor compared"
                ),
                Err(error) => tracing::info!(account, %error, "quota hold actor unavailable"),
            }
        }
    });
}
