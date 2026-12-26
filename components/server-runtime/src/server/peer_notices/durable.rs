//! Durable peer notice commit (S3). A peer notice (single, wave, reminder or
//! signal digest) is one `peer_notices` ledger row, written atomically with the
//! recipient's rollback-safe `sessions.queue` copy and the retirement of the
//! watches it settles; the live queue row is admitted afterwards. A crash at
//! any point leaves either nothing, or a ledger row that recovery
//! reconciles against the queue, echoes and dispatch records.
use super::*;
use crate::core::WorkOwner;
use crate::prompt_origin::DeliveryOrigin;
use crate::store::{
    NewPeerNotice, NoticeDeliveryState, NoticeDispatchProvenance, PeerNoticeCommit, PeerNoticeKind,
    PeerWatchKey, PendingSnapshot, rebind_prefix,
};

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Everything one notice commit needs.
pub(in crate::server) struct Spec<'a> {
    pub sender: &'a str,
    pub owner: Option<&'a str>,
    /// The logical `completion_id` (`session-notice:...`).
    pub cmid: &'a str,
    pub kind: PeerNoticeKind,
    pub member_keys: Vec<String>,
    pub startup_failure_json: Option<String>,
    pub text: &'a str,
    /// Exact watches the notice settles (retired in the same transaction).
    pub watches: Vec<PeerWatchKey>,
}

pub(super) fn watch_key(record: &PeerWatch) -> PeerWatchKey {
    PeerWatchKey {
        sender: record.sender.clone(),
        target: record.target.clone(),
        prompt: record.prompt.clone(),
        generation: record.generation.clone(),
    }
}

pub(super) fn member_key(record: &PeerWatch) -> String {
    format!("{}:{}", record.target, record.prompt)
}

pub(super) fn startup_failure_json(seq: Option<u64>) -> Option<String> {
    seq.map(|seq| json!({ "startup_failure_seq": seq }).to_string())
}

/// The `notice_kind` of a watch notice from its logical id.
pub(super) fn watch_notice_kind(cmid: &str) -> PeerNoticeKind {
    if cmid.starts_with(&format!("{}wave:", crate::agent_model::PEER_NOTICE_PREFIX)) {
        PeerNoticeKind::Wave
    } else {
        PeerNoticeKind::Single
    }
}

/// What staging a notice left to do.
pub(in crate::server) enum Staged {
    /// Nothing to deliver (echoed, settled, claimed or recipient gone).
    Settled,
    /// The live queue row is admitted; wake it after releasing the commit.
    Queued { row_id: String },
    /// The row waits for its session, which has an actor and queues it itself.
    Told,
}

pub(in crate::server) async fn retire_watches(
    store: &Store,
    watches: &[PeerWatchKey],
) -> anyhow::Result<()> {
    for watch in watches {
        store
            .delete_peer_watch(&PeerWatch {
                sender: watch.sender.clone(),
                target: watch.target.clone(),
                prompt: watch.prompt.clone(),
                owner: None,
                kind: String::new(),
                started_at_ms: 0,
                generation: watch.generation.clone(),
                sender_created_at_ms: None,
                target_created_at_ms: None,
                terminal: None,
                reminders: String::new(),
            })
            .await?;
    }
    Ok(())
}

/// Stage one durable notice under the recipient's pending-commit fence.
pub(in crate::server) async fn stage(
    hub: &Hub,
    store: &Store,
    commit: &recovery::ConfirmedNoticeCommit,
    spec: &Spec<'_>,
) -> anyhow::Result<Staged> {
    let sender = spec.sender;
    match hub.work_owner(sender) {
        WorkOwner::Hub => {}
        WorkOwner::Actor => return leased::record(store, spec).await.map(|()| Staged::Told),
        WorkOwner::Nobody => anyhow::bail!("nobody has the peer notice sender now"),
    }
    let existing = store.peer_notice(sender, spec.cmid).await?;
    let mut effective = existing.as_ref().map_or_else(
        || spec.cmid.to_owned(),
        |row| row.ledger.effective_cmid().to_owned(),
    );
    if store.has_peer_notice_echo(sender, &effective).await? {
        retire_watches(store, &spec.watches).await?;
        return Ok(Staged::Settled);
    }
    if existing.as_ref().is_some_and(|row| {
        row.ledger.state != NoticeDeliveryState::Enqueued
            || row.ledger.dispatch_started_at_ms.is_some()
    }) {
        retire_watches(store, &spec.watches).await?;
        return Ok(Staged::Settled);
    }
    if hub.session_runtime_reconciliation_pending(sender) {
        anyhow::bail!("peer notice sender is still reconciling");
    }
    let foreign = store.notice_dispatch_provenance(sender, &effective).await?
        == NoticeDispatchProvenance::Foreign
        || hub.has_foreign_queued_cmid(sender, &effective);
    let text = existing
        .as_ref()
        .map_or(spec.text, |row| row.ledger.notice_text.as_str())
        .to_owned();
    if existing.is_none() {
        let notice = NewPeerNotice {
            completion_id: spec.cmid.to_owned(),
            parent_session_id: sender.to_owned(),
            notice_kind: spec.kind,
            membership_available: spec.kind != PeerNoticeKind::SignalDigest,
            member_keys: spec.member_keys.clone(),
            startup_failure_json: spec.startup_failure_json.clone(),
            clear_generation: store.session_widget_generation(sender).await.unwrap_or(0),
            notice_text: text.clone(),
            now_ms: now_ms(),
        };
        // A client dispatch already occupies the cmid: insert the row alone
        // and bind a fresh delivery cmid before any queue copy exists.
        let snapshot = if foreign {
            None
        } else {
            Some(
                hub.prepare_durable_peer_notice(sender, spec.owner, spec.cmid, &text)
                    .ok_or_else(|| anyhow::anyhow!("peer notice queue write not yet admitted"))?,
            )
        };
        let watches = if foreign { &[][..] } else { &spec.watches[..] };
        let pending = snapshot
            .as_ref()
            .map(|(queue, drafts)| PendingSnapshot { queue, drafts });
        let outcome = match spec.kind {
            PeerNoticeKind::Reminder => store.insert_peer_reminder_notice(&notice, pending).await?,
            PeerNoticeKind::SignalDigest => {
                store.insert_signal_digest_notice(&notice, pending).await?
            }
            _ => {
                store
                    .commit_peer_notice_and_retire_watches(&notice, watches, pending)
                    .await?
            }
        };
        if outcome == PeerNoticeCommit::RecipientUnavailable {
            retire_watches(store, &spec.watches).await?;
            return Ok(Staged::Settled);
        }
    }
    if foreign {
        effective = rebind(store, sender, spec.cmid).await?;
    }
    let row_id =
        recovery::write_confirmed_notice_queue(hub, commit, spec.owner, &effective, &text).await?;
    retire_watches(store, &spec.watches).await?;
    Ok(Staged::Queued { row_id })
}

/// Bind a fresh reserved `delivery_cmid` and return the effective cmid.
pub(in crate::server) async fn rebind(
    store: &Store,
    parent: &str,
    completion_id: &str,
) -> anyhow::Result<String> {
    let kind = crate::agent_model::NoticeKind::from_cmid(completion_id)
        .ok_or_else(|| anyhow::anyhow!("untracked notice cmid"))?;
    let prefix = rebind_prefix(kind).ok_or_else(|| anyhow::anyhow!("notice cannot rebind"))?;
    let fresh = format!("{prefix}{}", uuid::Uuid::new_v4());
    store
        .rebind_notice_delivery_cmid(parent, completion_id, &fresh, now_ms())
        .await?
        .ok_or_else(|| anyhow::anyhow!("notice can no longer rebind its delivery cmid"))
}

/// Stage, then wake the live row.
pub(in crate::server) async fn commit(
    state: &AppState,
    store: &Store,
    heartbeat: &PeerWatch,
    spec: Spec<'_>,
) -> anyhow::Result<()> {
    let guard = recovery::begin_confirmed_notice(&state.hub, spec.sender).await;
    let staged = stage(&state.hub, store, &guard, &spec).await?;
    drop(guard);
    match staged {
        Staged::Settled => {}
        Staged::Told => cache_metrics_api::heartbeat::completed(state, heartbeat, spec.cmid),
        Staged::Queued { row_id } => {
            cache_metrics_api::heartbeat::completed(state, heartbeat, spec.cmid);
            recovery::wake_confirmed_notice(&state.hub, spec.sender, &row_id);
        }
    }
    let mut sessions = vec![spec.sender];
    sessions.extend(spec.watches.iter().map(|watch| watch.target.as_str()));
    leased::changed(state, &sessions).await;
    Ok(())
}

/// Atomically retire an unclaimed reminder together with its queue copy.
/// Claimed, accepted or echoed reminders are left to reconciliation; a queue
/// row without a ledger row (in-memory mode, failed insert) is removed alone.
pub(super) async fn withdraw_reminder(hub: &Hub, store: Option<&Store>, sender: &str, cmid: &str) {
    let Some(store) = store else {
        hub.remove_queued_by_cmid(sender, cmid);
        return;
    };
    let moved = match store.watches_have_moved().await {
        Ok(true) => in_ledger::active(store, sender, cmid).await.map(|()| true),
        other => other,
    };
    match moved {
        Ok(false) => {}
        Ok(true) => return,
        Err(error) => {
            let error = format!("{error:#}");
            tracing::warn!(sender, cmid, error, "peer reminder was not taken back");
            return;
        }
    }
    let _commit = hub.pending_commit_lock(sender).await;
    let Some((mut queue, drafts)) = hub.durable_pending_snapshot(sender) else {
        return;
    };
    let existing = match store.peer_notice(sender, cmid).await {
        Ok(row) => row,
        Err(error) => {
            tracing::warn!(sender, cmid, %error, "peer reminder lookup failed; keeping ledger row");
            return;
        }
    };
    let effective = existing
        .as_ref()
        .map_or(cmid, |row| row.ledger.effective_cmid())
        .to_owned();
    let logical = existing
        .as_ref()
        .map_or(cmid, |row| row.ledger.completion_id.as_str())
        .to_owned();
    queue.retain(|row| row.cmid.as_deref() != Some(effective.as_str()));
    let result = store
        .withdraw_unclaimed_peer_reminder(
            sender,
            &logical,
            PendingSnapshot {
                queue: &queue,
                drafts: &drafts,
            },
            now_ms(),
        )
        .await;
    match result {
        Ok(true) => {
            hub.remove_queued_by_cmid(sender, &effective);
        }
        Ok(false) => {
            if existing.is_none() {
                hub.remove_queued_by_cmid(sender, &effective);
            }
        }
        Err(error) => {
            tracing::warn!(sender, cmid, %error, "peer reminder withdrawal will not retire its ledger row");
        }
    }
}

/// Whether `origin` is the trusted Controller peer-notice origin.
pub(in crate::server) fn is_session_notice_origin(origin: Option<&DeliveryOrigin>) -> bool {
    matches!(origin, Some(DeliveryOrigin::Cowboy { source }) if source == "session_notice")
}
