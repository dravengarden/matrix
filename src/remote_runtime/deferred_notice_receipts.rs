//! Durable persistence and reconciliation for `call-notice:` undelivered
//! receipts that arrive before `dispatch_worker_epoch` proof is written.
//!
//! If a worker emits `UndeliveredPrompt` and then exits or is replaced before
//! `dispatch_worker_epoch` commits, tearing down the broker connection would
//! drop the Controller's only copy of the receipt. Persisting the receipt
//! identity in `settings` before acknowledging the frame — and reconciling
//! whenever `dispatch_worker_epoch` commits or a Machine reconnects — preserves
//! recovery across worker exits, reconnects, and Controller restarts.

use std::collections::BTreeSet;

use anyhow::Result;

use super::notice_recovery::{
    PendingUndeliveredNotice, apply_validated_undelivered_requeue, canonical_notice_payload,
};
use crate::core::Hub;
use crate::store::{NoticeDeliveryState, Store};

const MAX_DEFERRED_UNDELIVERED_RECEIPTS: usize = 32;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct DeferredUndeliveredReceipt {
    cmid: String,
    command_id: String,
    worker_epoch: String,
    runtime_seq: u64,
    error: String,
}

fn setting_key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        crate::core::settings_keys::SESSION_PENDING_UNDELIVERED_NOTICES_PREFIX
    )
}

async fn load_receipts(store: &Store, session_id: &str) -> Result<Vec<DeferredUndeliveredReceipt>> {
    let key = setting_key(session_id);
    let Some(value) = store.get_setting(&key).await? else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_value(value).unwrap_or_default())
}

async fn save_receipts(
    store: &Store,
    session_id: &str,
    receipts: &[DeferredUndeliveredReceipt],
) -> Result<()> {
    let key = setting_key(session_id);
    let value = if receipts.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::to_value(receipts)?
    };
    store.put_setting(&key, &value).await
}

/// Durably record an unresolved `call-notice:` undelivered receipt while the
/// caller holds `hub.pending_commit_lock(&pending.session_id)`.
pub(super) async fn persist_deferred_receipt(
    store: &Store,
    pending: &PendingUndeliveredNotice,
) -> Result<()> {
    let mut receipts = load_receipts(store, &pending.session_id).await?;
    let duplicate = receipts.iter().any(|existing| {
        existing.cmid == pending.cmid
            && existing.command_id == pending.command_id
            && existing.worker_epoch == pending.worker_epoch
            && existing.runtime_seq == pending.runtime_seq
    });
    if duplicate {
        return Ok(());
    }
    if receipts.len() >= MAX_DEFERRED_UNDELIVERED_RECEIPTS {
        let drop_count = receipts
            .len()
            .saturating_add(1)
            .saturating_sub(MAX_DEFERRED_UNDELIVERED_RECEIPTS);
        receipts.drain(0..drop_count);
    }
    receipts.push(DeferredUndeliveredReceipt {
        cmid: pending.cmid.clone(),
        command_id: pending.command_id.clone(),
        worker_epoch: pending.worker_epoch.clone(),
        runtime_seq: pending.runtime_seq,
        error: pending.error.clone(),
    });
    save_receipts(store, &pending.session_id, &receipts).await
}

/// Reconcile any deferred `call-notice:` undelivered receipts for `session_id`
/// against persisted `dispatch_worker_epoch` proof. Caller must hold
/// `hub.pending_commit_lock(session_id)`.
pub(super) async fn reconcile_session_locked(hub: &Hub, store: &Store, session_id: &str) {
    let Ok(receipts) = load_receipts(store, session_id).await else {
        return;
    };
    if receipts.is_empty() {
        return;
    }
    let mut remaining = Vec::new();
    let mut changed = false;
    for receipt in receipts {
        let receipt_key = format!("worker:{}:{}", receipt.worker_epoch, receipt.runtime_seq);
        if hub.is_undelivered_key_seen(session_id, &receipt.cmid, &receipt_key) {
            changed = true;
            continue;
        }
        let delivery = match store
            .call_notice_by_parent_completion_id(session_id, &receipt.cmid)
            .await
        {
            Ok(Some(delivery)) => delivery,
            Ok(None) => {
                changed = true;
                continue;
            }
            Err(_) => {
                remaining.push(receipt);
                continue;
            }
        };
        if delivery.last_undelivered_key.as_deref() == Some(receipt_key.as_str()) {
            changed = true;
            continue;
        }
        let reopenable = delivery.state == NoticeDeliveryState::Enqueued
            || (delivery.state == NoticeDeliveryState::Unknown
                && delivery.reason.as_deref() == Some("dispatch_unconfirmed"));
        let cmd_matches =
            delivery.dispatch_command_id.as_deref() == Some(receipt.command_id.as_str());
        if !reopenable || delivery.dispatch_started_at_ms.is_none() || !cmd_matches {
            changed = true;
            continue;
        }
        let Some(persisted_epoch) = delivery.dispatch_worker_epoch.as_deref() else {
            remaining.push(receipt);
            continue;
        };
        if persisted_epoch != receipt.worker_epoch {
            changed = true;
            continue;
        }
        let Ok(Some((text, content))) =
            canonical_notice_payload(store, session_id, &receipt.cmid).await
        else {
            changed = true;
            continue;
        };
        let pending = PendingUndeliveredNotice {
            session_id: session_id.to_owned(),
            worker_epoch: receipt.worker_epoch.clone(),
            runtime_seq: receipt.runtime_seq,
            command_id: receipt.command_id.clone(),
            cmid: receipt.cmid.clone(),
            text: String::new(),
            content: Vec::new(),
            error: receipt.error.clone(),
            admitted: false,
        };
        match apply_validated_undelivered_requeue(
            hub,
            pending,
            text,
            content,
            Some(receipt.command_id.clone()),
            true,
            receipt_key,
        )
        .await
        {
            Ok(()) => changed = true,
            Err(_) => remaining.push(receipt),
        }
    }
    if changed {
        let _ = save_receipts(store, session_id, &remaining).await;
    }
}

pub(super) async fn reconcile_session(hub: &Hub, store: &Store, session_id: &str) {
    let _commit_guard = hub.pending_commit_lock(session_id).await;
    reconcile_session_locked(hub, store, session_id).await;
}

/// Reconcile persisted deferred `call-notice:` undelivered receipts for every
/// session owned by `machine_id` (used on Machine reconnect and Controller
/// restart). Scans persisted settings directly so reconciliation is neither
/// truncated by a page limit nor restricted to a subset of notice states.
pub async fn reconcile_deferred_undelivered_notices_for_machine(
    hub: &Hub,
    store: &Store,
    machine_id: &str,
) {
    let Ok(settings) = store.load_settings().await else {
        return;
    };
    let sessions: BTreeSet<String> = settings
        .into_iter()
        .filter_map(|(key, value)| {
            if value.is_null() {
                return None;
            }
            key.strip_prefix(crate::core::settings_keys::SESSION_PENDING_UNDELIVERED_NOTICES_PREFIX)
                .filter(|session_id| !session_id.is_empty())
                .map(str::to_owned)
        })
        .filter(|session_id| {
            hub.session_info(session_id)
                .is_some_and(|info| info.meta.machine_id == machine_id)
        })
        .collect();
    for session_id in sessions {
        reconcile_session(hub, store, &session_id).await;
    }
}
