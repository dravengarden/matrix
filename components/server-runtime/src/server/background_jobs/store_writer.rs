//! Write-behind store writer batching, transcript anchor rebasing, and
//! acknowledged lineage-freeze / clear serialization.

mod clear;
pub mod moved_lane;
mod passive;

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::time::Duration;

use super::super::*;
use super::in_flight_writes::{
    batch_gap, fail_write_ack, refuse_queue_save, store_write_ack_id, store_write_session_id,
};
use super::{NonEventWriteOutcome, apply_non_event_write};

mod dependencies;
use moved_lane::MovedLane;

/// Cap retained failed fire-and-forget items and payload bytes so a sustained
/// DB outage cannot grow Controller memory unboundedly even when consecutive
/// streaming events accumulate in one tail unit.
const MAX_PENDING_ITEMS: usize = 2048;
const MAX_PENDING_BYTES: usize = crate::core::STORE_BATCH_MAX_BYTES;
const MAX_QUARANTINED_SESSIONS: usize = 4096;
/// Consecutive drain cycles a FIFO head unit may fail with a positively
/// classified foreign-key violation (`23503` / SQLite `787`) before isolating
/// and dropping ONLY the poisoned session so healthy sessions behind it are not
/// wedged forever. Transient and unclassified global DB faults never advance
/// this counter and are never dropped.
const MAX_FK_HEAD_FAILURES: u32 = 3;
/// How long a shutdown waits for the ledger.
const LANE_SHUTDOWN: Duration = Duration::from_secs(5);
const IDLE_RETRY_INITIAL_MS: u64 = 250;
const IDLE_RETRY_MAX_MS: u64 = 2000;
const QUARANTINED_WRITE_ERROR: &str =
    "session creation conflicted with an existing session; write discarded";

/// Coalesces adjacent idempotent per-session metadata updates (`status`,
/// `agent_session_id`, `config_options`, `last_usage`) so reconnect/replay
/// bursts commit in one transaction while preserving strict FIFO ordering
/// against interleaved events and non-metadata writes.
struct PendingSessionMetadata {
    entries: BTreeMap<String, crate::store::SessionMetadataBatchEntry>,
    /// R4-F6 / R5-M5: Preceding coalesced `SetAgentSessionId` candidates in
    /// arrival order, charged against item and byte queue budgets so a
    /// purge-fenced later root ID falls back without bypassing backpressure.
    agent_session_id_fallbacks: HashMap<String, Vec<Option<String>>>,
    fallback_bytes: HashMap<String, usize>,
    entry_bytes: HashMap<String, usize>,
    bytes: usize,
}

impl PendingSessionMetadata {
    fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            agent_session_id_fallbacks: HashMap::new(),
            fallback_bytes: HashMap::new(),
            entry_bytes: HashMap::new(),
            bytes: 0,
        }
    }

    fn fallback_candidate_bytes(session_id: &str, candidate: &Option<String>) -> usize {
        session_id.len() + candidate.as_deref().map_or(0, str::len) + 64
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn item_count(&self) -> usize {
        self.entries.len()
            + self
                .agent_session_id_fallbacks
                .values()
                .map(Vec::len)
                .sum::<usize>()
    }

    fn estimated_bytes(&self) -> usize {
        self.bytes
    }

    fn account_session_bytes(&mut self, session_id: &str, added: usize) {
        let prev = self
            .entry_bytes
            .get(session_id)
            .copied()
            .unwrap_or_default();
        let next = prev.max(added);
        self.bytes = self.bytes.saturating_sub(prev).saturating_add(next);
        self.entry_bytes.insert(session_id.to_owned(), next);
    }

    fn record(&mut self, write: StoreWrite) {
        let write_bytes = crate::core::estimated_store_write_bytes(&write);
        match write {
            StoreWrite::UpdateStatus { session_id, status } => {
                self.account_session_bytes(&session_id, write_bytes);
                self.entries
                    .entry(session_id.clone())
                    .or_insert_with(|| crate::store::SessionMetadataBatchEntry {
                        session_id,
                        ..Default::default()
                    })
                    .status = Some(status);
            }
            StoreWrite::SetAgentSessionId {
                session_id,
                agent_session_id,
            } => {
                if agent_session_id
                    .as_deref()
                    .is_some_and(|id| id.contains('\0'))
                {
                    tracing::warn!(
                        session = %session_id,
                        "dropping malformed SetAgentSessionId containing NUL byte"
                    );
                    return;
                }
                self.account_session_bytes(&session_id, write_bytes);
                let entry = self.entries.entry(session_id.clone()).or_insert_with(|| {
                    crate::store::SessionMetadataBatchEntry {
                        session_id: session_id.clone(),
                        ..Default::default()
                    }
                });
                if let crate::store::NullableFieldUpdate::Set(prev) = &entry.agent_session_id
                    && prev != &agent_session_id
                {
                    let history = self
                        .agent_session_id_fallbacks
                        .entry(session_id.clone())
                        .or_default();
                    if history.last() != Some(prev) {
                        let added = Self::fallback_candidate_bytes(&session_id, prev);
                        history.push(prev.clone());
                        *self.fallback_bytes.entry(session_id).or_default() += added;
                        self.bytes = self.bytes.saturating_add(added);
                    }
                }
                entry.agent_session_id = crate::store::NullableFieldUpdate::Set(agent_session_id);
            }
            StoreWrite::UpdateConfigOptions {
                session_id,
                options,
            } => {
                self.account_session_bytes(&session_id, write_bytes);
                self.entries
                    .entry(session_id.clone())
                    .or_insert_with(|| crate::store::SessionMetadataBatchEntry {
                        session_id,
                        ..Default::default()
                    })
                    .config_options = Some(options);
            }
            StoreWrite::UpdateSessionUsage { session_id, usage } => {
                self.account_session_bytes(&session_id, write_bytes);
                self.entries
                    .entry(session_id.clone())
                    .or_insert_with(|| crate::store::SessionMetadataBatchEntry {
                        session_id,
                        ..Default::default()
                    })
                    .last_usage = crate::store::NullableFieldUpdate::Set(usage);
            }
            _ => {
                unreachable!("only coalesced session metadata writes enter PendingSessionMetadata")
            }
        }
    }

    fn remove_session(&mut self, session_id: &str) {
        self.entries.remove(session_id);
        self.agent_session_id_fallbacks.remove(session_id);
        if let Some(removed) = self.fallback_bytes.remove(session_id) {
            self.bytes = self.bytes.saturating_sub(removed);
        }
        if let Some(removed) = self.entry_bytes.remove(session_id) {
            self.bytes = self.bytes.saturating_sub(removed);
        }
    }

    async fn flush(&mut self, store: &Store) -> BatchFlushOutcome {
        if self.entries.is_empty() {
            return BatchFlushOutcome::Committed;
        }
        let entries: Vec<crate::store::SessionMetadataBatchEntry> =
            std::mem::take(&mut self.entries).into_values().collect();
        let saved_entry_bytes = std::mem::take(&mut self.entry_bytes);
        let saved_bytes = std::mem::replace(&mut self.bytes, 0);
        let mut last_error = None;
        for attempt in 0..4 {
            match store.apply_session_metadata_batch(&entries).await {
                Ok(()) => {
                    self.agent_session_id_fallbacks.clear();
                    self.fallback_bytes.clear();
                    return BatchFlushOutcome::Committed;
                }
                Err(error) => {
                    let terminal = crate::store::is_terminal_store_write_error(&error);
                    last_error = Some(error);
                    if terminal {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50 * (1 << attempt))).await;
                }
            }
        }
        let outcome = match last_error.as_ref() {
            Some(error) => {
                if let Some(uuid) =
                    crate::store::native_conversation_purges::native_conversation_purge_conflict_id(
                        error,
                    )
                {
                    BatchFlushOutcome::PurgeConflict(uuid.to_owned())
                } else if crate::store::is_terminal_store_write_error(error) {
                    BatchFlushOutcome::TerminalFailure
                } else if crate::store::is_foreign_key_violation_error(error) {
                    BatchFlushOutcome::ForeignKeyFailure
                } else {
                    BatchFlushOutcome::RetryableFailure
                }
            }
            None => BatchFlushOutcome::RetryableFailure,
        };
        if let Some(error) = last_error {
            tracing::error!(
                %error,
                sessions = entries.len(),
                ?outcome,
                "store writer exhausted session-metadata batch retries"
            );
        }
        for entry in entries {
            self.entries.insert(entry.session_id.clone(), entry);
        }
        self.entry_bytes = saved_entry_bytes;
        self.bytes = saved_bytes;
        outcome
    }

    fn restore_entry(
        &mut self,
        entry: crate::store::SessionMetadataBatchEntry,
        fallbacks: Vec<Option<String>>,
        saved_entry_bytes: &HashMap<String, usize>,
    ) {
        let bytes = saved_entry_bytes
            .get(&entry.session_id)
            .copied()
            .unwrap_or_default();
        self.bytes = self.bytes.saturating_add(bytes);
        self.entry_bytes.insert(entry.session_id.clone(), bytes);
        if !fallbacks.is_empty() {
            let fb_bytes: usize = fallbacks
                .iter()
                .map(|c| Self::fallback_candidate_bytes(&entry.session_id, c))
                .sum();
            self.bytes = self.bytes.saturating_add(fb_bytes);
            self.fallback_bytes
                .insert(entry.session_id.clone(), fb_bytes);
            self.agent_session_id_fallbacks
                .insert(entry.session_id.clone(), fallbacks);
        }
        self.entries.insert(entry.session_id.clone(), entry);
    }

    async fn apply_entry_isolating_purge_conflicts(
        store: &Store,
        entry: &mut crate::store::SessionMetadataBatchEntry,
        fallbacks: &mut Vec<Option<String>>,
    ) -> (Result<(), anyhow::Error>, bool) {
        let mut dropped_blocked_root = false;
        loop {
            match store
                .apply_session_metadata_batch(std::slice::from_ref(entry))
                .await
            {
                Ok(()) => return (Ok(()), dropped_blocked_root),
                Err(error)
                    if crate::store::native_conversation_purges::is_native_conversation_purge_conflict(&error)
                        && !entry.agent_session_id.is_unchanged() =>
                {
                    dropped_blocked_root = true;
                    if let Some(prev) = fallbacks.pop() {
                        tracing::warn!(
                            %error,
                            session = %entry.session_id,
                            "dropping blocked purging agent_session_id update; falling back to preceding coalesced candidate"
                        );
                        entry.agent_session_id = crate::store::NullableFieldUpdate::Set(prev);
                    } else {
                        tracing::warn!(
                            %error,
                            session = %entry.session_id,
                            "dropping blocked purging agent_session_id update; preserving remaining metadata fields"
                        );
                        entry.agent_session_id = crate::store::NullableFieldUpdate::Unchanged;
                        if entry.is_empty() {
                            return (Ok(()), dropped_blocked_root);
                        }
                    }
                }
                Err(error) => return (Err(error), dropped_blocked_root),
            }
        }
    }

    async fn isolate_and_drop_poisoned_sessions(
        &mut self,
        store: &Store,
    ) -> (bool, Vec<(String, u64)>) {
        let entries: Vec<crate::store::SessionMetadataBatchEntry> =
            std::mem::take(&mut self.entries).into_values().collect();
        let mut saved_fallbacks = std::mem::take(&mut self.agent_session_id_fallbacks);
        self.fallback_bytes.clear();
        let total = entries.len();
        let saved_entry_bytes = std::mem::take(&mut self.entry_bytes);
        self.bytes = 0;
        let mut committed = 0usize;
        let mut saw_retryable = false;
        let mut poisoned = Vec::new();
        let mut dropped = Vec::new();
        for mut entry in entries {
            let mut fallbacks = saved_fallbacks
                .remove(&entry.session_id)
                .unwrap_or_default();
            let (result, dropped_blocked_root) =
                Self::apply_entry_isolating_purge_conflicts(store, &mut entry, &mut fallbacks)
                    .await;
            if dropped_blocked_root {
                dropped.push((entry.session_id.clone(), 0));
            }
            match result {
                Ok(()) => committed += 1,
                Err(error)
                    if crate::store::is_terminal_store_write_error(&error)
                        || crate::store::is_foreign_key_violation_error(&error) =>
                {
                    poisoned.push((entry, fallbacks, error));
                }
                Err(_) => {
                    saw_retryable = true;
                    self.restore_entry(entry, fallbacks, &saved_entry_bytes);
                }
            }
        }
        if total > 1 && committed == 0 && saw_retryable {
            // Zero slices committed alongside a retryable/unclassified error:
            // keep non-committed poisoned slices for retry, while preserving
            // any already-isolated blocked purge drops in `dropped`.
            for (entry, fallbacks, _) in poisoned {
                self.restore_entry(entry, fallbacks, &saved_entry_bytes);
            }
            return (false, dropped);
        }
        for (entry, _fallbacks, error) in poisoned {
            tracing::error!(
                %error,
                session = %entry.session_id,
                "dropping poisoned session-metadata entry after isolated constraint failure"
            );
            dropped.push((entry.session_id, 0));
        }
        (!saw_retryable, dropped)
    }
}

struct PendingEventBatch {
    quotas: BTreeMap<(String, u64), Vec<u8>>,
    events: BTreeMap<(String, u64), Envelope>,
    event_bytes: HashMap<(String, u64), usize>,
    highwaters: HashMap<String, u64>,
    anchors: Vec<crate::transcript_anchors::AnchorWrite>,
    occurrences: Vec<crate::task_notifications::Occurrence>,
    bytes: usize,
}

impl PendingEventBatch {
    fn new() -> Self {
        Self {
            quotas: BTreeMap::new(),
            events: BTreeMap::new(),
            event_bytes: HashMap::new(),
            highwaters: HashMap::new(),
            anchors: Vec::new(),
            occurrences: Vec::new(),
            bytes: 0,
        }
    }

    fn is_empty(&self) -> bool {
        self.events.is_empty()
            && self.highwaters.is_empty()
            && self.anchors.is_empty()
            && self.occurrences.is_empty()
    }

    fn item_count(&self) -> usize {
        self.events
            .len()
            .max(self.highwaters.len())
            .saturating_add(self.occurrences.len())
    }

    fn estimated_bytes(&self) -> usize {
        self.bytes
            .saturating_add(self.quotas.values().map(Vec::len).sum::<usize>())
            .saturating_add(self.anchors.len().saturating_mul(64))
            .saturating_add(self.occurrences.len().saturating_mul(128))
            .saturating_add(self.highwaters.len().saturating_mul(64))
    }

    fn insert_event(&mut self, reduced: Envelope) {
        let key = (reduced.session_id.clone(), reduced.seq);
        let new_bytes =
            crate::core::estimated_store_write_bytes(&StoreWrite::AppendEvent(reduced.clone()));
        let old_bytes = self.event_bytes.insert(key.clone(), new_bytes).unwrap_or(0);
        self.bytes = self
            .bytes
            .saturating_sub(old_bytes)
            .saturating_add(new_bytes);
        self.events.insert(key, reduced);
    }

    fn remove_session(&mut self, session_id: &str) {
        let keys: Vec<(String, u64)> = self
            .events
            .keys()
            .filter(|(sid, _)| sid == session_id)
            .cloned()
            .collect();
        for key in keys {
            self.quotas.remove(&key);
            self.events.remove(&key);
            if let Some(removed) = self.event_bytes.remove(&key) {
                self.bytes = self.bytes.saturating_sub(removed);
            }
        }
        self.highwaters.remove(session_id);
        self.anchors
            .retain(|anchor| anchor.session_id != session_id);
        self.occurrences.retain(|occ| occ.session_id != session_id);
    }

    async fn flush(&mut self, store: &Store, reducer: &mut EventReducer) -> BatchFlushOutcome {
        let workflow_turn_ends: Vec<(String, u64, String)> = self
            .events
            .values()
            .filter_map(|env| match &env.event {
                crate::agent_model::Event::TurnEnd { stop_reason, .. } => {
                    Some((env.session_id.clone(), env.seq, stop_reason.clone()))
                }
                _ => None,
            })
            .collect();
        let workflow_prompt_echoes: Vec<(String, u64)> = self
            .events
            .values()
            .filter_map(|env| match &env.event {
                crate::agent_model::Event::Update { update }
                    if update
                        .get("sessionUpdate")
                        .and_then(serde_json::Value::as_str)
                        == Some("user_message_chunk") =>
                {
                    Some((env.session_id.clone(), env.seq))
                }
                _ => None,
            })
            .collect();
        let outcome = flush_event_batch_classified(
            store,
            reducer,
            &mut self.events,
            &mut self.highwaters,
            &mut self.anchors,
            &mut self.occurrences,
        )
        .await;
        if outcome == BatchFlushOutcome::Committed {
            passive::committed(store, std::mem::take(&mut self.quotas)).await;
            if !workflow_prompt_echoes.is_empty() {
                super::super::workflows::reconcile::notify_prompt_echoes_committed(
                    workflow_prompt_echoes,
                );
            }
            if !workflow_turn_ends.is_empty() {
                super::super::workflows::reconcile::notify_turn_ends_committed(workflow_turn_ends);
            }
        }
        if self.events.is_empty() {
            self.event_bytes.clear();
            self.bytes = 0;
        }
        outcome
    }

    fn session_ids(&self) -> BTreeSet<String> {
        let mut sessions = BTreeSet::new();
        for (sid, _) in self.events.keys() {
            sessions.insert(sid.clone());
        }
        for sid in self.highwaters.keys() {
            sessions.insert(sid.clone());
        }
        for anchor in &self.anchors {
            sessions.insert(anchor.session_id.clone());
        }
        for occ in &self.occurrences {
            sessions.insert(occ.session_id.clone());
        }
        sessions
    }

    fn take_session_slice(&mut self, sid: &str) -> PendingEventBatch {
        let mut slice = PendingEventBatch::new();
        let keys: Vec<(String, u64)> = self
            .events
            .keys()
            .filter(|(k, _)| k == sid)
            .cloned()
            .collect();
        for key in keys {
            if let Some(env) = self.events.remove(&key) {
                if let Some(removed) = self.event_bytes.remove(&key) {
                    self.bytes = self.bytes.saturating_sub(removed);
                }
                if let Some(quota) = self.quotas.remove(&key) {
                    slice.quotas.insert(key, quota);
                }
                slice.insert_event(env);
            }
        }
        if let Some(hw) = self.highwaters.remove(sid) {
            slice.highwaters.insert(sid.to_owned(), hw);
        }
        let mut kept_anchors = Vec::with_capacity(self.anchors.len());
        for anchor in std::mem::take(&mut self.anchors) {
            if anchor.session_id == sid {
                slice.anchors.push(anchor);
            } else {
                kept_anchors.push(anchor);
            }
        }
        self.anchors = kept_anchors;
        let mut kept_occurrences = Vec::with_capacity(self.occurrences.len());
        for occ in std::mem::take(&mut self.occurrences) {
            if occ.session_id == sid {
                slice.occurrences.push(occ);
            } else {
                kept_occurrences.push(occ);
            }
        }
        self.occurrences = kept_occurrences;
        slice
    }

    fn merge_slice(&mut self, slice: PendingEventBatch) {
        self.quotas.extend(slice.quotas);
        for (_, env) in slice.events {
            self.insert_event(env);
        }
        for (sid, hw) in slice.highwaters {
            self.highwaters
                .entry(sid)
                .and_modify(|cur| *cur = (*cur).max(hw))
                .or_insert(hw);
        }
        self.anchors.extend(slice.anchors);
        self.occurrences.extend(slice.occurrences);
    }

    fn min_event_seq(&self) -> u64 {
        let min_ev = self.events.keys().map(|(_, seq)| *seq).min();
        let min_anchor = self.anchors.iter().map(|a| a.seq).min();
        match (min_ev, min_anchor) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            // Highwater-only or occurrence-only drop affects the prefix conservatively.
            (None, None) => 0,
        }
    }

    fn remove_purge_conflict_reference(
        &mut self,
        blocked_uuid: &str,
        reducer: &mut EventReducer,
    ) -> Option<u64> {
        let mut min_seq: Option<u64> = None;
        let blocked_keys: Vec<(String, u64)> = self
            .events
            .iter()
            .filter(|(_, env)| {
                crate::store::native_conversation_purges::envelope_subagent_child_uuid(env)
                    .as_deref()
                    == Some(blocked_uuid)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in blocked_keys {
            min_seq = Some(min_seq.map_or(key.1, |cur| cur.min(key.1)));
            self.quotas.remove(&key);
            self.events.remove(&key);
            if let Some(removed) = self.event_bytes.remove(&key) {
                self.bytes = self.bytes.saturating_sub(removed);
            }
        }
        let mut kept_anchors = Vec::with_capacity(self.anchors.len());
        for anchor in std::mem::take(&mut self.anchors) {
            if crate::store::native_conversation_purges::anchor_subagent_child_uuid(&anchor)
                .as_deref()
                == Some(blocked_uuid)
            {
                min_seq = Some(min_seq.map_or(anchor.seq, |cur| cur.min(anchor.seq)));
                reducer.forget_anchor(&anchor.session_id, &anchor.key);
            } else {
                kept_anchors.push(anchor);
            }
        }
        self.anchors = kept_anchors;
        min_seq
    }

    async fn flush_session_slice_isolating_purge_conflicts(
        &mut self,
        sid: &str,
        store: &Store,
        reducer: &mut EventReducer,
    ) -> (BatchFlushOutcome, Option<u64>) {
        let mut dropped_min_seq: Option<u64> = None;
        loop {
            match self.flush(store, reducer).await {
                BatchFlushOutcome::PurgeConflict(blocked_uuid) => {
                    let Some(seq) = self.remove_purge_conflict_reference(&blocked_uuid, reducer)
                    else {
                        return (
                            BatchFlushOutcome::PurgeConflict(blocked_uuid),
                            dropped_min_seq,
                        );
                    };
                    dropped_min_seq = Some(dropped_min_seq.map_or(seq, |cur| cur.min(seq)));
                    tracing::warn!(
                        session = %sid,
                        blocked_uuid = %blocked_uuid,
                        min_seq = seq,
                        remaining_events = self.events.len(),
                        "isolated blocked purging subagent reference; retrying remaining healthy session events"
                    );
                    if self.is_empty() {
                        return (BatchFlushOutcome::Committed, dropped_min_seq);
                    }
                }
                other => return (other, dropped_min_seq),
            }
        }
    }

    async fn isolate_and_drop_poisoned_sessions(
        &mut self,
        store: &Store,
        reducer: &mut EventReducer,
    ) -> (bool, Vec<(String, u64)>) {
        let sessions = self.session_ids();
        let total = sessions.len();
        let mut committed = 0usize;
        let mut saw_retryable = false;
        let mut poisoned: Vec<(String, PendingEventBatch)> = Vec::new();
        let mut dropped: Vec<(String, u64)> = Vec::new();
        for sid in sessions {
            let mut slice = self.take_session_slice(&sid);
            let (outcome, partial_dropped) = slice
                .flush_session_slice_isolating_purge_conflicts(&sid, store, reducer)
                .await;
            if let Some(seq) = partial_dropped {
                dropped.push((sid.clone(), seq));
            }
            match outcome {
                BatchFlushOutcome::Committed if slice.is_empty() => committed += 1,
                BatchFlushOutcome::ForeignKeyFailure
                | BatchFlushOutcome::TerminalFailure
                | BatchFlushOutcome::PurgeConflict(_) => {
                    poisoned.push((sid, slice));
                }
                BatchFlushOutcome::Committed | BatchFlushOutcome::RetryableFailure => {
                    saw_retryable = true;
                    self.merge_slice(slice);
                }
            }
        }
        if total > 1 && committed == 0 && saw_retryable {
            // Zero slices committed alongside a retryable/unclassified error:
            // retain non-isolated poisoned slices for retry, while preserving
            // any already-removed purge-conflict event seqs in `dropped` so
            // lineage prefix freeze never acknowledges an incomplete transcript.
            for (_, slice) in poisoned {
                self.merge_slice(slice);
            }
            return (false, dropped);
        }
        for (sid, slice) in poisoned {
            let min_seq = slice.min_event_seq();
            tracing::error!(
                session = %sid,
                dropped_events = slice.events.len(),
                min_seq,
                "dropping poisoned session event slice after isolated constraint failure"
            );
            dropped.push((sid, min_seq));
        }
        (!saw_retryable, dropped)
    }
}

/// Durable units queued in arrival order. Adjacent event batches
/// coalesce into one `Events` unit and adjacent session metadata writes coalesce
/// into one `Metadata` unit, while any barrier (`Other`, or an alternating
/// `Events`/`Metadata` boundary) seals the preceding unit so later writes can
/// never overtake an earlier dependency; independent failed units are isolated.
enum PendingUnit {
    Events(PendingEventBatch),
    Metadata(PendingSessionMetadata),
    Other { write: StoreWrite, bytes: usize },
}

struct DrainResult {
    all_ok: bool,
    priority_ok: bool,
    dropped_sessions: HashSet<String>,
}

struct PendingQueue {
    passive: passive::Pending,
    units: VecDeque<PendingUnit>,
    quarantined_sessions: HashSet<String>,
    /// Lowest event sequence (or `0` for unsequenced/metadata drops) lost per
    /// session after poison isolation, so `FreezeLineagePrefix` never
    /// acknowledges a prefix `[0, before_seq)` as durable if any earlier event
    /// below `before_seq` was dropped in this or a prior drain.
    dropped_session_min_seq: HashMap<String, u64>,
    retry_state: dependencies::RetryState,
    /// Clears that the lane acknowledges, once the ledger has cleared too.
    ledger_clears: HashSet<String>,
}

impl PendingQueue {
    fn new() -> Self {
        Self {
            passive: passive::Pending::default(),
            units: VecDeque::new(),
            quarantined_sessions: HashSet::new(),
            dropped_session_min_seq: HashMap::new(),
            retry_state: dependencies::RetryState::default(),
            ledger_clears: HashSet::new(),
        }
    }

    fn is_quarantined(&self, session_id: &str) -> bool {
        self.quarantined_sessions.contains(session_id)
    }

    fn record_dropped_session(&mut self, session_id: String, min_seq: u64) {
        if self.dropped_session_min_seq.len() >= MAX_QUARANTINED_SESSIONS
            && !self.dropped_session_min_seq.contains_key(&session_id)
        {
            self.dropped_session_min_seq.clear();
        }
        self.dropped_session_min_seq
            .entry(session_id)
            .and_modify(|cur| *cur = (*cur).min(min_seq))
            .or_insert(min_seq);
    }

    fn clear_dropped_session(&mut self, session_id: &str) {
        self.dropped_session_min_seq.remove(session_id);
    }

    fn lost_writes_before(&self, session_id: &str, before_seq: u64) -> bool {
        self.dropped_session_min_seq
            .get(session_id)
            .is_some_and(|&min_seq| min_seq < before_seq || before_seq == 0)
    }

    fn quarantine_session(
        &mut self,
        session_id: &str,
        reducer: &mut EventReducer,
        acks: Option<&crate::core::StoreAckSink>,
    ) {
        if self.quarantined_sessions.len() >= MAX_QUARANTINED_SESSIONS {
            self.quarantined_sessions.clear();
        }
        self.passive.usage(session_id, None);
        self.quarantined_sessions.insert(session_id.to_owned());
        reducer.clear_session(session_id);
        let mut retained = VecDeque::with_capacity(self.units.len());
        while let Some(unit) = self.units.pop_front() {
            match unit {
                PendingUnit::Events(mut batch) => {
                    batch.remove_session(session_id);
                    if !batch.is_empty() {
                        retained.push_back(PendingUnit::Events(batch));
                    }
                }
                PendingUnit::Metadata(mut meta) => {
                    meta.remove_session(session_id);
                    if !meta.is_empty() {
                        retained.push_back(PendingUnit::Metadata(meta));
                    }
                }
                PendingUnit::Other { write, .. } => {
                    if let Some(filtered) = self.filter_incoming_write(write, acks) {
                        let bytes = crate::core::estimated_store_write_bytes(&filtered);
                        retained.push_back(PendingUnit::Other {
                            write: filtered,
                            bytes,
                        });
                    }
                }
            }
        }
        self.units = retained;
    }

    fn filter_incoming_write(
        &self,
        write: StoreWrite,
        acks: Option<&crate::core::StoreAckSink>,
    ) -> Option<StoreWrite> {
        if let Some(sid) = store_write_session_id(&write)
            && self.is_quarantined(sid)
        {
            tracing::warn!(
                session = %sid,
                "dropping write for a quarantined session (identity conflict or unknown Clear)"
            );
            fail_write_ack(&write, acks, QUARANTINED_WRITE_ERROR);
            refuse_queue_save(&write, QUARANTINED_WRITE_ERROR);
            return None;
        }
        match write {
            StoreWrite::SetSessionsTrashed {
                mut session_ids,
                trashed_at_ms,
                mut cascade,
            } => {
                session_ids.retain(|id| !self.is_quarantined(id));
                cascade.retain(|(child, root)| {
                    !self.is_quarantined(child) && !self.is_quarantined(root)
                });
                (!session_ids.is_empty()).then_some(StoreWrite::SetSessionsTrashed {
                    session_ids,
                    trashed_at_ms,
                    cascade,
                })
            }
            StoreWrite::UpdateSessionPlacement { mut placements } => {
                placements.retain(|(id, _)| !self.is_quarantined(id));
                (!placements.is_empty())
                    .then_some(StoreWrite::UpdateSessionPlacement { placements })
            }
            StoreWrite::UpdateSessionOrder { mut order } => {
                order.retain(|id| !self.is_quarantined(id));
                (!order.is_empty()).then_some(StoreWrite::UpdateSessionOrder { order })
            }
            other => Some(other),
        }
    }

    fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// Sessions with a write that failed and is tried again.
    fn retrying(&self) -> HashSet<&str> {
        let units = self.units.iter();
        units.filter_map(PendingUnit::other_lane).collect()
    }

    fn retained_items(&self) -> usize {
        self.units
            .iter()
            .map(|unit| match unit {
                PendingUnit::Events(batch) => batch.item_count(),
                PendingUnit::Metadata(meta) => meta.item_count(),
                PendingUnit::Other { .. } => 1,
            })
            .fold(0usize, usize::saturating_add)
    }

    fn retained_bytes(&self) -> usize {
        self.units
            .iter()
            .map(|unit| match unit {
                PendingUnit::Events(batch) => batch.estimated_bytes(),
                PendingUnit::Metadata(meta) => meta.estimated_bytes(),
                PendingUnit::Other { bytes, .. } => *bytes,
            })
            .fold(0usize, usize::saturating_add)
    }

    fn at_capacity(&self) -> bool {
        self.retained_items() >= MAX_PENDING_ITEMS || self.retained_bytes() >= MAX_PENDING_BYTES
    }

    fn has_uncommitted_for(&self, session_id: &str) -> bool {
        self.units
            .iter()
            .any(|unit| unit.dependencies().affects(session_id))
    }

    fn pending_anchor(&self, session_id: &str, key: &str) -> Option<u64> {
        self.units.iter().rev().find_map(|unit| match unit {
            PendingUnit::Events(batch) => batch
                .anchors
                .iter()
                .rev()
                .find(|write| write.session_id == session_id && write.key == key)
                .map(|write| write.seq),
            PendingUnit::Metadata(_) | PendingUnit::Other { .. } => None,
        })
    }

    fn tail_events_mut(&mut self) -> &mut PendingEventBatch {
        if !matches!(self.units.back(), Some(PendingUnit::Events(_))) {
            self.units
                .push_back(PendingUnit::Events(PendingEventBatch::new()));
        }
        match self.units.back_mut() {
            Some(PendingUnit::Events(batch)) => batch,
            _ => unreachable!("tail was just ensured to be PendingUnit::Events"),
        }
    }

    fn push_metadata(&mut self, write: StoreWrite) {
        if let Some(PendingUnit::Metadata(meta)) = self.units.back_mut() {
            meta.record(write);
            return;
        }
        let mut meta = PendingSessionMetadata::new();
        meta.record(write);
        if !meta.is_empty() {
            self.units.push_back(PendingUnit::Metadata(meta));
        }
    }

    fn push_other(&mut self, write: StoreWrite) {
        let bytes = crate::core::estimated_store_write_bytes(&write);
        self.units.push_back(PendingUnit::Other { write, bytes });
    }
}

/// Drain write-behind intents in small batches. Streaming text/tool updates are
/// reduced to stable rows before persistence, and transient usage/session-info
/// frames only advance the durable sequence watermark.
#[cfg(test)]
pub async fn run_store_writer(
    store: Store,
    rx: StoreReceiver,
    health: Arc<PersistenceHealth>,
    shutdown: watch::Receiver<bool>,
) {
    run_store_writer_with_acks(store, rx, health, shutdown, None).await;
}

pub async fn run_store_writer_with_acks(
    store: Store,
    rx: StoreReceiver,
    health: Arc<PersistenceHealth>,
    shutdown: watch::Receiver<bool>,
    acks: Option<crate::core::StoreAckSink>,
) {
    run_store_writer_with_lane(store, rx, health, shutdown, acks, None).await;
}

/// See [`run_store_writer_with_floors`].
pub async fn run_store_writer_with_lane(
    store: Store,
    rx: StoreReceiver,
    health: Arc<PersistenceHealth>,
    shutdown: watch::Receiver<bool>,
    acks: Option<crate::core::StoreAckSink>,
    lane: Option<moved_lane::LaneConfig>,
) {
    let mut initial_floors = Vec::new();
    match store.load_all_lineage_edges().await {
        Ok(edges) => {
            for edge in edges {
                if edge.segment_id.is_none() && !edge.display_detached && edge.before_seq > 0 {
                    initial_floors.push((edge.parent_session_id, edge.before_seq));
                }
            }
        }
        Err(error) => {
            tracing::error!(%error, "store writer failed to load lineage freeze floors");
            health.mark_failed_batch();
            if let Some(acks) = acks {
                acks.fail_all("store writer failed to load lineage state");
            }
            return;
        }
    }
    if let Ok(reserved_floors) = store.load_reserved_duplicate_freeze_floors().await {
        initial_floors.extend(reserved_floors);
    }
    run_store_writer_with_floors(store, rx, health, shutdown, acks, initial_floors, lane).await;
}

/// `lane` is where the rows of moved sessions go. Without it the main Store
/// refuses them.
pub async fn run_store_writer_with_floors(
    store: Store,
    rx: StoreReceiver,
    health: Arc<PersistenceHealth>,
    shutdown: watch::Receiver<bool>,
    acks: Option<crate::core::StoreAckSink>,
    initial_freeze_floors: Vec<(String, u64)>,
    lane: Option<moved_lane::LaneConfig>,
) {
    let lane = match lane {
        None => None,
        Some(config) => match MovedLane::start(&store, config, acks.clone()).await {
            Ok(lane) => Some(lane),
            Err(error) => {
                tracing::error!(%error, "store writer failed to list the moved sessions");
                health.mark_failed_batch();
                if let Some(acks) = acks {
                    acks.fail_all("store writer failed to list the moved sessions");
                }
                return;
            }
        },
    };
    write_until_closed(
        store,
        rx,
        health,
        shutdown,
        acks,
        initial_freeze_floors,
        lane,
    )
    .await;
}

/// Start what the lane can start, and write what it has released.
async fn pump_lane(
    lane: &mut Option<MovedLane>,
    store: &Store,
    reducer: &mut EventReducer,
    queue: &mut PendingQueue,
    acks: Option<&crate::core::StoreAckSink>,
) -> bool {
    let mut ok = true;
    while let Some(lane) = lane {
        let ready = lane.pump(&queue.retrying());
        if ready.is_empty() {
            break;
        }
        ok &= apply_released(lane, store, reducer, queue, ready, acks).await;
    }
    ok
}

async fn apply_released(
    lane: &MovedLane,
    store: &Store,
    reducer: &mut EventReducer,
    queue: &mut PendingQueue,
    writes: Vec<StoreWrite>,
    acks: Option<&crate::core::StoreAckSink>,
) -> bool {
    // The lane sees the turn ends of its sessions, so it keeps their usage.
    let metered = lane.usage_in(&writes);
    queue.ledger_clears = lane.clears_in(&writes);
    let ok = apply_store_batch_with_acks(store, reducer, queue, writes, acks).await;
    for id in metered {
        queue.passive.usage(&id, None);
    }
    ok
}

async fn lane_changed(lane: &mut Option<MovedLane>) {
    match lane {
        Some(lane) if lane.is_active() => lane.changed().await,
        _ => std::future::pending().await,
    }
}

/// Let the lane finish what it has begun. What is not durable by the end was
/// not acknowledged.
async fn close_lane(
    lane: &mut Option<MovedLane>,
    store: &Store,
    reducer: &mut EventReducer,
    queue: &mut PendingQueue,
    acks: Option<&crate::core::StoreAckSink>,
) -> bool {
    let until = tokio::time::Instant::now() + LANE_SHUTDOWN;
    let mut ok = true;
    loop {
        if let Some(lane) = lane {
            lane.close();
        }
        ok &= pump_lane(lane, store, reducer, queue, acks).await;
        let active = lane.as_ref().is_some_and(MovedLane::is_active);
        let changed = tokio::time::timeout_at(until, lane_changed(lane));
        if !active || changed.await.is_err() {
            return ok;
        }
    }
}

async fn write_until_closed(
    store: Store,
    mut rx: StoreReceiver,
    health: Arc<PersistenceHealth>,
    mut shutdown: watch::Receiver<bool>,
    acks: Option<crate::core::StoreAckSink>,
    initial_freeze_floors: Vec<(String, u64)>,
    mut lane: Option<MovedLane>,
) {
    let mut reducer = EventReducer::default();
    for (session_id, before_seq) in initial_freeze_floors {
        reducer.set_freeze_floor(&session_id, before_seq);
    }
    // Retain dependency order across loop iterations; a failed Session
    // cannot block independent Session writes, but barriers still cover
    // their exact preceding scope.
    let mut queue = PendingQueue::new();
    let mut retry_backoff_ms = IDLE_RETRY_INITIAL_MS;
    let mut draining = *shutdown.borrow();
    if draining {
        rx.close();
    }
    loop {
        if !pump_lane(&mut lane, &store, &mut reducer, &mut queue, acks.as_ref()).await {
            health.mark_failed_batch();
        }
        if queue.at_capacity() && !draining {
            let healthy = queue
                .drain(&store, &mut reducer, acks.as_ref())
                .await
                .all_ok;
            if !healthy {
                health.mark_failed_batch();
                if !queue.can_isolate_pressure() {
                    health.set_writer_backlog(
                        queue.retained_items(),
                        queue.retained_bytes(),
                        queue.saturated_lanes().len(),
                    );

                    tokio::select! {
                        biased;
                        changed = shutdown.changed() => {
                            if changed.is_err() || *shutdown.borrow() {
                                rx.close();
                                draining = true;
                            }
                        }
                        () = tokio::time::sleep(Duration::from_millis(IDLE_RETRY_INITIAL_MS)) => {}
                    }
                    continue;
                }
            }
        }
        let limited = if draining {
            HashSet::new()
        } else {
            queue.saturated_lanes()
        };
        health.set_writer_backlog(
            queue.retained_items(),
            queue.retained_bytes(),
            limited.len(),
        );
        rx.set_limited_lanes(limited);
        let has_retained = !queue.is_empty();
        let first = tokio::select! {
            biased;
            changed = shutdown.changed(), if !draining => {
                if changed.is_err() || *shutdown.borrow() {
                    rx.close();
                    draining = true;
                }
                continue;
            }
            () = tokio::time::sleep(Duration::from_millis(retry_backoff_ms)), if !draining && has_retained => {
                if queue.drain(&store, &mut reducer, acks.as_ref()).await.all_ok {
                    retry_backoff_ms = IDLE_RETRY_INITIAL_MS;
                } else {
                    health.mark_failed_batch();
                    retry_backoff_ms = retry_backoff_ms.saturating_mul(2).min(IDLE_RETRY_MAX_MS);
                }
                continue;
            }
            write = rx.recv_ready() => write,
            () = lane_changed(&mut lane) => continue,
        };
        let Some(first) = first else { break };
        let byte_budget = MAX_PENDING_BYTES.saturating_sub(queue.retained_bytes());
        let item_budget = MAX_PENDING_ITEMS
            .saturating_sub(queue.retained_items())
            .clamp(1, 256);
        let mut bytes = crate::core::estimated_store_write_bytes(&first);
        let mut gap = batch_gap(&first);
        let mut batch = vec![first];
        while batch.len() < item_budget && bytes < byte_budget {
            match tokio::time::timeout(gap, rx.recv_ready()).await {
                Ok(Some(write)) => {
                    bytes = bytes.saturating_add(crate::core::estimated_store_write_bytes(&write));
                    gap = gap.min(batch_gap(&write));
                    batch.push(write);
                }
                Ok(None) | Err(_) => break,
            }
        }
        let written = if let Some(lane) = &mut lane {
            let batch = lane.take_batch(batch, &mut reducer, &mut queue.passive);
            apply_released(lane, &store, &mut reducer, &mut queue, batch, acks.as_ref()).await
        } else {
            apply_store_batch_with_acks(&store, &mut reducer, &mut queue, batch, acks.as_ref())
                .await
        };
        if written {
            if queue.is_empty() {
                retry_backoff_ms = IDLE_RETRY_INITIAL_MS;
            }
        } else {
            health.mark_failed_batch();
        }
    }
    if let Some(lane) = &mut lane {
        let left = lane.end_handovers();
        let left = lane.take_batch(left, &mut reducer, &mut queue.passive);
        if !apply_released(lane, &store, &mut reducer, &mut queue, left, acks.as_ref()).await {
            health.mark_failed_batch();
        }
    }
    if !close_lane(&mut lane, &store, &mut reducer, &mut queue, acks.as_ref()).await {
        health.mark_failed_batch();
    }
    if !queue
        .drain(&store, &mut reducer, acks.as_ref())
        .await
        .all_ok
    {
        health.mark_failed_batch();
    }
    health.set_writer_backlog(
        queue.retained_items(),
        queue.retained_bytes(),
        queue.saturated_lanes().len(),
    );
    if let Some(acks) = acks {
        acks.fail_all("store writer shut down");
    }
    tracing::info!("store writer shutting down (channel closed)");
}

#[cfg(test)]
pub async fn apply_store_batch(
    store: &Store,
    reducer: &mut EventReducer,
    writes: Vec<StoreWrite>,
) -> bool {
    let mut queue = PendingQueue::new();
    apply_store_batch_with_acks(store, reducer, &mut queue, writes, None).await
}

async fn apply_append_event(
    store: &Store,
    reducer: &mut EventReducer,
    queue: &mut PendingQueue,
    env: Envelope,
) {
    let anchor = match &env.event {
        Event::Update { update } => crate::transcript_anchors::anchor_key(update),
        _ => None,
    };
    let pending_anchor = anchor
        .as_deref()
        .and_then(|key| queue.pending_anchor(&env.session_id, key));
    let pending = queue.tail_events_mut();
    pending
        .occurrences
        .extend(notifications::occurrence_of(&env));
    pending
        .highwaters
        .entry(env.session_id.clone())
        .and_modify(|n| *n = (*n).max(env.seq.saturating_add(1)))
        .or_insert_with(|| env.seq.saturating_add(1));
    let mut unresolved = None;
    let floor = reducer.freeze_floor(&env.session_id);
    if let (Some(key), Some(seq)) = (anchor.as_deref(), pending_anchor) {
        if seq >= floor {
            reducer.adopt_anchor(&env.session_id, key, seq);
        } else {
            pending
                .anchors
                .push(crate::transcript_anchors::AnchorWrite {
                    session_id: env.session_id.clone(),
                    key: key.to_owned(),
                    seq: env.seq,
                    rebase: true,
                });
        }
    } else if let Some(key) = anchor.as_deref() {
        if reducer.knows_anchor(&env.session_id, key) {
            if reducer
                .anchor_seq(&env.session_id, key)
                .is_some_and(|seq| seq < floor)
            {
                pending
                    .anchors
                    .push(crate::transcript_anchors::AnchorWrite {
                        session_id: env.session_id.clone(),
                        key: key.to_owned(),
                        seq: env.seq,
                        rebase: true,
                    });
            }
        } else {
            match resolve_durable_anchor(store, &env.session_id, key).await {
                Ok(Some(seq)) if seq >= floor => reducer.adopt_anchor(&env.session_id, key, seq),
                Ok(Some(_)) => pending
                    .anchors
                    .push(crate::transcript_anchors::AnchorWrite {
                        session_id: env.session_id.clone(),
                        key: key.to_owned(),
                        seq: env.seq,
                        rebase: true,
                    }),
                Ok(None) => pending
                    .anchors
                    .push(crate::transcript_anchors::AnchorWrite {
                        session_id: env.session_id.clone(),
                        key: key.to_owned(),
                        seq: env.seq,
                        rebase: false,
                    }),
                Err(error) => {
                    tracing::warn!(%error, session = %env.session_id, key, "transcript anchor lookup failed");
                    unresolved = Some((env.session_id.clone(), key.to_owned()));
                }
            }
        }
    }
    if let Some(reduced) = reducer.reduce(env) {
        pending.insert_event(reduced);
    }
    if let Some((session_id, key)) = unresolved {
        reducer.forget_anchor(&session_id, &key);
    }
}

async fn apply_store_batch_with_acks(
    store: &Store,
    reducer: &mut EventReducer,
    queue: &mut PendingQueue,
    writes: Vec<StoreWrite>,
    acks: Option<&crate::core::StoreAckSink>,
) -> bool {
    let mut ok = true;
    for write in writes {
        let Some(write) = queue.filter_incoming_write(write, acks) else {
            ok = false;
            continue;
        };
        match write {
            StoreWrite::FreezeLineagePrefix {
                session_id,
                before_seq,
                ack_id,
            } => {
                reducer.set_freeze_floor(&session_id, before_seq);
                if let Some(id) = ack_id {
                    let drain = queue
                        .drain_barrier(store, reducer, acks, Some(&session_id))
                        .await;
                    if queue.is_quarantined(&session_id) {
                        if let Some(acks) = acks {
                            acks.complete(id, Err(QUARANTINED_WRITE_ERROR.to_owned()));
                        }
                        ok = false;
                        continue;
                    }
                    let lost_prefix = queue.lost_writes_before(&session_id, before_seq)
                        || drain.dropped_sessions.contains(&session_id);
                    let flushed = !queue.has_uncommitted_for(&session_id) && !lost_prefix;
                    ok &= drain.all_ok && flushed;
                    if let Some(acks) = acks {
                        acks.complete(
                            id,
                            if flushed {
                                Ok(true)
                            } else if lost_prefix {
                                Err("Pending writes were lost before lineage freeze".to_owned())
                            } else {
                                Err("Pending writes could not be flushed before lineage freeze"
                                    .to_owned())
                            },
                        );
                    }
                }
            }
            StoreWrite::Barrier {
                session_id, ack_id, ..
            } => {
                let (settled, failure) = if let Some(session_id) = session_id {
                    (
                        queue
                            .flush_session_evidence(store, reducer, acks, &session_id)
                            .await,
                        "Pending Session evidence could not be confirmed",
                    )
                } else {
                    (
                        queue.drain_barrier(store, reducer, acks, None).await.all_ok
                            && queue.is_empty(),
                        "Pending store writes could not be persisted before barrier",
                    )
                };
                ok &= settled;
                if let (Some(id), Some(acks)) = (ack_id, acks) {
                    acks.complete(
                        id,
                        if settled {
                            Ok(true)
                        } else {
                            Err(failure.to_owned())
                        },
                    );
                }
            }
            StoreWrite::RecordOccurrence(occurrence) => {
                queue.tail_events_mut().occurrences.push(occurrence);
            }
            StoreWrite::UpdateStatus { .. }
            | StoreWrite::SetAgentSessionId { .. }
            | StoreWrite::UpdateConfigOptions { .. } => queue.push_metadata(write),
            StoreWrite::UpdateSessionUsage {
                ref session_id,
                ref usage,
            } => {
                queue
                    .passive
                    .usage(session_id, usage.as_ref().map(|u| &u.raw));
                queue.push_metadata(write);
            }
            StoreWrite::AppendEvent(env) => {
                if let Some(quota) = queue.passive.observe(&env) {
                    queue
                        .tail_events_mut()
                        .quotas
                        .insert((env.session_id.clone(), env.seq), quota);
                }
                apply_append_event(store, reducer, queue, env).await;
            }
            StoreWrite::Moved {
                session_id,
                mark: crate::core::MovedMark::SetAside(report),
            } => {
                ok &= queue
                    .drain_barrier(store, reducer, acks, Some(&session_id))
                    .await
                    .all_ok;
                // Without a report whoever waits for it gives up.
                if !queue.is_quarantined(&session_id)
                    && !queue.has_uncommitted_for(&session_id)
                    && !queue.lost_writes_before(&session_id, u64::MAX)
                {
                    report.stored(reducer.open_rows(&session_id));
                }
            }
            StoreWrite::ClearEvents { ref session_id, .. } => {
                queue.passive.usage(session_id, None);
                ok &= clear::apply_clear_events(store, reducer, queue, &write, acks).await;
            }
            other => {
                if let (Some(session_id), Some(id)) =
                    (store_write_session_id(&other), store_write_ack_id(&other))
                    && !matches!(
                        other,
                        StoreWrite::Barrier { .. } | StoreWrite::FreezeLineagePrefix { .. }
                    )
                {
                    ok &= drain_and_apply_acked_write(
                        store, reducer, queue, session_id, id, &other, acks,
                    )
                    .await;
                } else {
                    queue.push_other(other);
                }
            }
        }
    }
    ok &= queue.drain(store, reducer, acks).await.all_ok;
    ok
}

async fn drain_and_apply_acked_write(
    store: &Store,
    reducer: &mut EventReducer,
    queue: &mut PendingQueue,
    session_id: &str,
    ack_id: u64,
    write: &StoreWrite,
    acks: Option<&crate::core::StoreAckSink>,
) -> bool {
    let mut ok = queue
        .drain_barrier(store, reducer, acks, Some(session_id))
        .await
        .all_ok;
    let blocked = if queue.is_quarantined(session_id) {
        Some(QUARANTINED_WRITE_ERROR)
    } else if queue.has_uncommitted_for(session_id) {
        Some("Blocked by an earlier failed durable write in this dependency scope; retry shortly")
    } else {
        None
    };
    if let Some(reason) = blocked {
        if let Some(acks) = acks {
            acks.complete(ack_id, Err(reason.to_owned()));
        }
        return false;
    }
    ok &= apply_non_event_write(store, write, acks).await == NonEventWriteOutcome::Committed;
    ok
}

#[cfg(test)]
mod queue_budget_tests {
    use super::*;

    #[test]
    fn retained_queue_enforces_byte_budget_for_single_tail_event_unit() {
        let mut queue = PendingQueue::new();
        let big_payload = "x".repeat(2 * 1024 * 1024);
        for seq in 1..=5 {
            queue.tail_events_mut().insert_event(Envelope {
                session_id: "sess-big".to_owned(),
                seq,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": big_payload}
                    }),
                },
                cmid: None,
            });
        }
        assert_eq!(
            queue.units.len(),
            1,
            "all events coalesced in one tail unit"
        );
        assert!(
            queue.retained_bytes() >= MAX_PENDING_BYTES,
            "retained byte charge must track event payloads"
        );
        assert!(
            queue.at_capacity(),
            "at_capacity must trip on retained byte budget even with 1 unit"
        );
    }
}
