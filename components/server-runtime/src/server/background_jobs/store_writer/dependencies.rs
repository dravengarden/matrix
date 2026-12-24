//! Dependency-scoped drain of the legacy StoreWrite queue. This changes
//! scheduling, not the legacy durable write formats or Hub admission.
use super::*;
use std::collections::HashMap;
use tokio::time::Instant;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) enum Dependencies {
    Sessions(BTreeSet<String>),
    /// Unknown or genuinely topology/service-wide writes remain global.
    Global,
}

impl Dependencies {
    fn one(id: &str) -> Self {
        Self::Sessions(BTreeSet::from([id.to_owned()]))
    }

    fn empty() -> Self {
        Self::Sessions(BTreeSet::new())
    }

    pub(super) fn affects(&self, id: &str) -> bool {
        match self {
            Self::Global => true,
            Self::Sessions(ids) => ids.contains(id),
        }
    }

    fn intersects(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Sessions(a), Self::Sessions(b)) => !a.is_disjoint(b),
            (Self::Sessions(ids), Self::Global) | (Self::Global, Self::Sessions(ids)) => {
                !ids.is_empty()
            }
            (Self::Global, Self::Global) => true,
        }
    }

    fn include(&mut self, other: &Self) {
        match (&mut *self, other) {
            (Self::Sessions(a), Self::Sessions(b)) => a.extend(b.iter().cloned()),
            (_, Self::Global) => *self = Self::Global,
            (Self::Global, _) => {}
        }
    }
}

impl PendingUnit {
    pub(super) fn dependencies(&self) -> Dependencies {
        match self {
            Self::Events(batch) => Dependencies::Sessions(batch.session_ids()),
            Self::Metadata(meta) => Dependencies::Sessions(meta.entries.keys().cloned().collect()),
            Self::Other { write, .. } => write
                .persistence_ordering_lane()
                .map_or(Dependencies::Global, Dependencies::one),
        }
    }

    fn splittable(&self) -> bool {
        match self {
            Self::Events(batch) => batch.session_ids().len() > 1,
            Self::Metadata(meta) => meta.entries.len() > 1,
            Self::Other { .. } => false,
        }
    }

    /// A batch is a collection of independent per-session updates, not an
    /// atomic cross-session operation. Only these units may be split.
    fn into_slices(self) -> Vec<Self> {
        match self {
            Self::Events(mut batch) => batch
                .session_ids()
                .into_iter()
                .map(|id| Self::Events(batch.take_session_slice(&id)))
                .collect(),
            Self::Metadata(mut meta) => {
                let entries = std::mem::take(&mut meta.entries);
                entries
                    .into_values()
                    .map(|entry| {
                        let mut slice = PendingSessionMetadata::new();
                        let fallbacks = meta
                            .agent_session_id_fallbacks
                            .remove(&entry.session_id)
                            .unwrap_or_default();
                        slice.restore_entry(entry, fallbacks, &meta.entry_bytes);
                        Self::Metadata(slice)
                    })
                    .collect()
            }
            other => vec![other],
        }
    }
}

#[derive(Default)]
pub(super) struct RetryState {
    lanes: HashMap<Dependencies, LaneRetry>,
}

struct LaneRetry {
    fk_failures: u32,
    attempts: u32,
    retry_at: Instant,
}

impl RetryState {
    fn ready(&self, scope: &Dependencies) -> bool {
        self.lanes
            .iter()
            .all(|(pending, lane)| !pending.intersects(scope) || lane.retry_at <= Instant::now())
    }

    fn failure(&mut self, scope: &Dependencies) -> &mut LaneRetry {
        let lane = self.lanes.entry(scope.clone()).or_insert(LaneRetry {
            fk_failures: 0,
            attempts: 0,
            retry_at: Instant::now(),
        });
        lane.attempts = lane.attempts.saturating_add(1);
        let delay = IDLE_RETRY_INITIAL_MS
            .saturating_mul(1 << lane.attempts.saturating_sub(1).min(3))
            .min(IDLE_RETRY_MAX_MS);
        lane.retry_at = Instant::now() + Duration::from_millis(delay);
        lane
    }

    fn foreign_key_exhausted(&mut self, scope: &Dependencies) -> bool {
        let lane = self.failure(scope);
        lane.fk_failures = lane.fk_failures.saturating_add(1);
        lane.fk_failures >= MAX_FK_HEAD_FAILURES
    }

    fn settled(&mut self, scope: &Dependencies) {
        self.lanes.remove(scope);
    }

    fn retain_pending(&mut self, units: &VecDeque<PendingUnit>) {
        self.lanes
            .retain(|scope, _| units.iter().any(|unit| unit.dependencies() == *scope));
    }
}

struct Attempt {
    done: bool,
    split: bool,
    dropped: Vec<(String, u64)>,
    quarantine: Option<String>,
    healthy: bool,
}

impl Attempt {
    fn complete() -> Self {
        Self {
            done: true,
            split: false,
            dropped: vec![],
            quarantine: None,
            healthy: true,
        }
    }
    fn retry() -> Self {
        Self {
            done: false,
            healthy: false,
            ..Self::complete()
        }
    }
    fn partition() -> Self {
        Self {
            done: false,
            split: true,
            ..Self::complete()
        }
    }
}

impl PendingQueue {
    /// A single failed lane may borrow the retained budget (including the
    /// existing oversized-item exception). Keep one independent intake
    /// opportunity; if it also fails, ordinary global backpressure resumes.
    pub(super) fn can_isolate_pressure(&self) -> bool {
        let limited = self.saturated_lanes();
        let Some(id) = limited.iter().next().filter(|_| limited.len() == 1) else {
            return false;
        };
        let scope = Dependencies::one(id);
        self.units.iter().all(|unit| unit.dependencies() == scope)
    }

    pub(super) fn saturated_lanes(&self) -> HashSet<String> {
        let mut costs = HashMap::<String, (usize, usize)>::new();
        for unit in &self.units {
            let Dependencies::Sessions(ids) = unit.dependencies() else {
                continue;
            };
            if ids.len() != 1 {
                continue;
            }
            let id = ids.into_iter().next().expect("single lane");
            let (items, bytes) = match unit {
                PendingUnit::Events(batch) => (batch.item_count(), batch.estimated_bytes()),
                PendingUnit::Metadata(meta) => (meta.item_count(), meta.estimated_bytes()),
                PendingUnit::Other { bytes, .. } => (1, *bytes),
            };
            let cost = costs.entry(id).or_default();
            cost.0 = cost.0.saturating_add(items);
            cost.1 = cost.1.saturating_add(bytes);
        }
        costs
            .into_iter()
            .filter_map(|(id, (items, bytes))| {
                (items >= MAX_PENDING_ITEMS / 2 || bytes >= MAX_PENDING_BYTES / 2).then_some(id)
            })
            .collect()
    }

    /// Preserve arrival order along each dependency lane, while attempting
    /// independent ready lanes even if one head remains unavailable.
    pub(super) async fn drain(
        &mut self,
        store: &Store,
        reducer: &mut EventReducer,
        acks: Option<&crate::core::StoreAckSink>,
    ) -> DrainResult {
        self.drain_prioritizing(store, reducer, acks, None, false)
            .await
    }

    pub(super) async fn drain_barrier(
        &mut self,
        store: &Store,
        reducer: &mut EventReducer,
        acks: Option<&crate::core::StoreAckSink>,
        session: Option<&str>,
    ) -> DrainResult {
        let priority = session.map_or(Dependencies::Global, Dependencies::one);
        self.drain_prioritizing(store, reducer, acks, Some(&priority), false)
            .await
    }

    /// A cold prompt-evidence read must not wait for independent lanes.
    /// Retain global ordering whenever a topology/service write is pending;
    /// those writes (and their predecessors) can affect the target.
    pub(super) async fn flush_session_evidence(
        &mut self,
        store: &Store,
        reducer: &mut EventReducer,
        acks: Option<&crate::core::StoreAckSink>,
        session_id: &str,
    ) -> bool {
        let priority = Dependencies::one(session_id);
        let drain = self
            .drain_prioritizing(store, reducer, acks, Some(&priority), true)
            .await;
        drain.priority_ok
            && !self.is_quarantined(session_id)
            && !self.has_uncommitted_for(session_id)
            && !self.lost_writes_before(session_id, 0)
            && !drain.dropped_sessions.contains(session_id)
    }

    async fn drain_prioritizing(
        &mut self,
        store: &Store,
        reducer: &mut EventReducer,
        acks: Option<&crate::core::StoreAckSink>,
        priority: Option<&Dependencies>,
        evidence_only: bool,
    ) -> DrainResult {
        let mut all_ok = true;
        let mut priority_ok = true;
        // Without a global predecessor, split independent batches and leave
        // unrelated writes for the ordinary drain after the read fence.
        let isolate = evidence_only
            && !self
                .units
                .iter()
                .any(|unit| unit.dependencies() == Dependencies::Global);
        let mut blocked = Dependencies::empty();
        let mut dropped_sessions = HashSet::new();
        let mut index = 0;
        while index < self.units.len() {
            let scope = self.units[index].dependencies();
            let explicit_flush = priority.is_some_and(|priority| priority.intersects(&scope));
            if isolate {
                if !explicit_flush {
                    index += 1;
                    continue;
                }
                if self.units[index].splittable() {
                    self.partition_at(index);
                    continue;
                }
            }
            if blocked.intersects(&scope) || (!explicit_flush && !self.retry_state.ready(&scope)) {
                if self.units[index].splittable() {
                    self.partition_at(index);
                    continue;
                }
                blocked.include(&scope);
                index += 1;
                all_ok = false;
                priority_ok &= !explicit_flush;
                continue;
            }
            let mut unit = self.units.remove(index).expect("pending index");
            let attempt = attempt_unit(
                &mut unit,
                &scope,
                &mut self.retry_state,
                store,
                reducer,
                acks,
            )
            .await;
            if attempt.split {
                self.units.insert(index, unit);
                self.partition_at(index);
                continue;
            }
            all_ok &= attempt.healthy;
            priority_ok &= !explicit_flush || attempt.healthy;
            for (id, min_seq) in attempt.dropped {
                dropped_sessions.insert(id.clone());
                self.record_dropped_session(id, min_seq);
            }
            if attempt.done {
                self.retry_state.settled(&scope);
                if let Some(id) = attempt.quarantine {
                    self.quarantine_session(&id, reducer, acks);
                    // Quarantine can remove retained earlier units. Rewalk,
                    // respecting blocked scopes and retry deadlines.
                    index = 0;
                }
            } else {
                self.units.insert(index, unit);
                blocked.include(&scope);
                index += 1;
                all_ok = false;
            }
        }
        self.retry_state.retain_pending(&self.units);
        DrainResult {
            all_ok: all_ok && self.units.is_empty(),
            priority_ok,
            dropped_sessions,
        }
    }

    fn partition_at(&mut self, index: usize) {
        let unit = self.units.remove(index).expect("pending index");
        for (offset, slice) in unit.into_slices().into_iter().enumerate() {
            self.units.insert(index + offset, slice);
        }
    }
}

async fn attempt_unit(
    unit: &mut PendingUnit,
    scope: &Dependencies,
    retry: &mut RetryState,
    store: &Store,
    reducer: &mut EventReducer,
    acks: Option<&crate::core::StoreAckSink>,
) -> Attempt {
    let can_split = unit.splittable();
    match unit {
        PendingUnit::Events(batch) => {
            let outcome = batch.flush(store, reducer).await;
            if outcome == BatchFlushOutcome::Committed && batch.is_empty() {
                return Attempt::complete();
            }
            if can_split {
                return Attempt::partition();
            }
            if !needs_isolation(&outcome, scope, retry) {
                return Attempt::retry();
            }
            let (isolated, dropped) = batch
                .isolate_and_drop_poisoned_sessions(store, reducer)
                .await;
            Attempt {
                done: isolated && batch.is_empty(),
                dropped,
                ..Attempt::retry()
            }
        }
        PendingUnit::Metadata(meta) => {
            let outcome = meta.flush(store).await;
            if outcome == BatchFlushOutcome::Committed && meta.is_empty() {
                return Attempt::complete();
            }
            if can_split {
                return Attempt::partition();
            }
            if !needs_isolation(&outcome, scope, retry) {
                return Attempt::retry();
            }
            let (isolated, dropped) = meta.isolate_and_drop_poisoned_sessions(store).await;
            Attempt {
                done: isolated && meta.is_empty(),
                dropped,
                ..Attempt::retry()
            }
        }
        PendingUnit::Other { write, .. } => attempt_other(write, scope, retry, store, acks).await,
    }
}

fn needs_isolation(
    outcome: &BatchFlushOutcome,
    scope: &Dependencies,
    retry: &mut RetryState,
) -> bool {
    match outcome {
        BatchFlushOutcome::Committed | BatchFlushOutcome::RetryableFailure => {
            retry.failure(scope);
            false
        }
        BatchFlushOutcome::ForeignKeyFailure => retry.foreign_key_exhausted(scope),
        BatchFlushOutcome::TerminalFailure | BatchFlushOutcome::PurgeConflict(_) => {
            retry.failure(scope);
            true
        }
    }
}

async fn attempt_other(
    write: &StoreWrite,
    scope: &Dependencies,
    retry: &mut RetryState,
    store: &Store,
    acks: Option<&crate::core::StoreAckSink>,
) -> Attempt {
    match apply_non_event_write(store, write, acks).await {
        NonEventWriteOutcome::Committed => Attempt::complete(),
        NonEventWriteOutcome::RetryableFailure => {
            retry.failure(scope);
            Attempt::retry()
        }
        NonEventWriteOutcome::ForeignKeyFailure => {
            if matches!(write, StoreWrite::InsertSession(_)) {
                retry.failure(scope);
                return Attempt::retry();
            }
            if !retry.foreign_key_exhausted(scope) {
                return Attempt::retry();
            }
            tracing::error!(
                "store writer dropping FK-poisoned scoped write after repeated failures"
            );
            fail_write_ack(
                write,
                acks,
                "durable write dropped after repeated foreign-key failures",
            );
            refuse_queue_save(write, "its session is not in the Store");
            Attempt {
                done: true,
                dropped: store_write_session_id(write)
                    .map(|id| (id.to_owned(), 0))
                    .into_iter()
                    .collect(),
                ..Attempt::retry()
            }
        }
        // The transcript and the evidence of the session are not concerned, so
        // neither its lane nor a later read of them has to hear of it.
        NonEventWriteOutcome::Fenced => {
            refuse_queue_save(write, "an actor has the session");
            Attempt {
                done: true,
                ..Attempt::retry()
            }
        }
        NonEventWriteOutcome::TerminalFailure | NonEventWriteOutcome::SessionInsertConflict => {
            refuse_queue_save(write, "the Store cannot hold it");
            let mut result = Attempt {
                done: true,
                ..Attempt::retry()
            };
            if let StoreWrite::InsertSession(meta) = write {
                result.quarantine = Some(meta.id.clone());
            } else if let Some(id) = store_write_session_id(write) {
                result.dropped.push((id.to_owned(), 0));
            }
            result
        }
    }
}
