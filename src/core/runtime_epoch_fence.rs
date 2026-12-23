//! Clear conversation fences the worker epochs of the context it discards.
//!
//! A dormant Clear recycles no worker, and a live one forgets the replaced
//! worker once its reset is acknowledged. Runtime frames carry their worker
//! epoch but no context identity, so without this fence a frame the old
//! worker emitted late (or a Machine re-reported on reconnect) repopulates the
//! fresh context: usage and its compaction mark, the native id that a later
//! wake would resume, configuration, transcript rows such as plans, and
//! pending permissions.
//!
//! Each epoch is bound to the context generation in which it was first
//! admitted; Clear advances the generation. Clear also records the native id
//! it discarded in a persisted session setting, so a worker still running it
//! is fenced whenever it reports that id: unseen by this Controller, first
//! reported without one, or re-reported after a Controller restart. The
//! generation map itself is Controller-local; after a restart every epoch that
//! does not report a discarded id is admitted, so the current context's replay
//! is never refused.
//!
//! Projection holds [`Hub::runtime_projection_guard`] from admission until it
//! has written, and Clear takes it exclusively while it advances the fence, so
//! a frame admitted before Clear cannot write after it.
//!
//! Durability: Clear deletes the transcript, forgets the native id and records
//! this fence in one store transaction (`StoreWrite::ClearEvents`); if it
//! fails, the store keeps both the transcript and the old context. Context
//! renewal and a fork reset persist the id and fence together without the
//! transcript (`StoreWrite::ClearAgentSession`).
//!
//! The fence is final. A Clear whose reset is cancelled (its replacement's
//! launch admission denied before the stop left) does not readmit the worker
//! it kept: the session fails closed as Crashed, and the next prompt or Retry
//! recycles it into a fresh worker.
//!
//! Known limit: an old epoch this Controller first sees after a restart, that
//! has not yet reported a discarded native id, can project frames that carry
//! no id until it does. Closing it needs a context identity on the wire.

//! The decisions are the `epoch` session rules; this file keeps the guard and
//! the stored list of discarded native ids.

use super::{Hub, rule_inputs::rule_now, settings_keys};
use crate::matrix_session_rules::{Rules, clear, epoch, settled};

/// How the fence classifies one runtime frame's worker epoch.
pub use crate::matrix_session_rules::epoch::Verdict as RuntimeEpoch;

#[derive(Default)]
pub(super) struct EpochFence(epoch::State);

impl EpochFence {
    /// Start a new context: every epoch admitted so far is fenced.
    pub(super) fn advance(&mut self) {
        let discard = epoch::Command::Discard;
        self.0 = settled(epoch::WorkerEpochs::decide(&self.0, discard, rule_now())).state;
    }

    /// `discarded`: the frame reports a native id Clear discarded.
    fn classify(&mut self, epoch: &str, discarded: bool) -> RuntimeEpoch {
        // Most frames only read.
        if let Some(verdict) = self.0.known(epoch, discarded) {
            return verdict;
        }
        let report = epoch::Command::Report {
            epoch: epoch.to_owned(),
            discarded,
        };
        let decided = settled(epoch::WorkerEpochs::decide(&self.0, report, rule_now()));
        self.0 = decided.state;
        // A report always gets its verdict.
        (decided.events.first().copied()).unwrap_or(RuntimeEpoch::Fenced)
    }
}

fn cleared_key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        settings_keys::SESSION_CLEARED_NATIVE_PREFIX
    )
}

impl Hub {
    /// Held by runtime projection from its admission check until its writes
    /// land; Clear advances the fence under the exclusive side.
    pub fn runtime_projection_guard(&self) -> parking_lot::RwLockReadGuard<'_, ()> {
        self.inner.runtime_projection.read_recursive()
    }

    pub(super) fn runtime_projection_exclusive(&self) -> parking_lot::RwLockWriteGuard<'_, ()> {
        self.inner.runtime_projection.write()
    }

    fn cleared_native(&self, session_id: &str) -> Vec<String> {
        self.setting(&cleared_key(session_id))
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    /// Record a native id Clear discarded (bounded, newest last) in memory and
    /// return the fence setting, which Clear persists in the same transaction
    /// that forgets the session's native id.
    pub(super) fn record_cleared_native(
        &self,
        session_id: &str,
        native: Option<String>,
    ) -> (String, serde_json::Value) {
        let (key, fence) = self.fence_discarding(session_id, native);
        self.with_settings_mut(|settings| {
            Self::commit_setting_locked(settings, key.clone(), fence.clone())
        });
        (key, fence)
    }

    /// The fence that discarding `native` would record; changes nothing.
    pub(super) fn fence_discarding(
        &self,
        session_id: &str,
        native: Option<String>,
    ) -> (String, serde_json::Value) {
        let mut cleared = self.cleared_native(session_id);
        let agents = self
            .session_info(session_id)
            .map_or(1, |info| info.meta.agent_count);
        clear::discard(&mut cleared, native, clear::natives_kept(agents));
        (cleared_key(session_id), serde_json::json!(cleared))
    }

    /// The fence setting as Clear persists it with the transcript deletion.
    pub(super) fn cleared_fence(&self, session_id: &str) -> (String, serde_json::Value) {
        (
            cleared_key(session_id),
            serde_json::json!(self.cleared_native(session_id)),
        )
    }

    /// Whether a runtime frame or snapshot from `epoch` may project into the
    /// session's current context. `native` is the native session id the frame
    /// reports, if any. Unknown sessions are left to the other fences.
    pub fn admit_runtime_epoch(&self, session_id: &str, epoch: &str, native: Option<&str>) -> bool {
        self.classify_runtime_epoch(session_id, epoch, native) == RuntimeEpoch::Current
    }

    /// [`Self::admit_runtime_epoch`] with the reason for a refusal.
    pub fn classify_runtime_epoch(
        &self,
        session_id: &str,
        epoch: &str,
        native: Option<&str>,
    ) -> RuntimeEpoch {
        let discarded = self.is_discarded(session_id, epoch, native);
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return RuntimeEpoch::Current;
        };
        session.runtime_epochs.classify(epoch, discarded)
    }

    /// Whether a Clear discarded this worker, or the conversation it reports.
    fn is_discarded(&self, session_id: &str, epoch: &str, native: Option<&str>) -> bool {
        let has = |ids: Vec<String>, id: &str| ids.iter().any(|one| one == id);
        // What a worker of a cleared conversation left unread at the Machine must
        // not come back after a restart. The ledger knows it by its epoch.
        native.is_some_and(|native| has(self.cleared_native(session_id), native))
            || (self.output_is_in_ledger(session_id)
                && has(self.cleared_workers(session_id), epoch))
    }

    /// Whether the worker of a moved session has to be replaced before the next
    /// prompt, because a Clear discarded it. The Clear does that itself, unless
    /// the Controller stops in between.
    pub(crate) fn needs_new_worker(&self, worker: &crate::runtime_wire::WorkerSnapshot) -> bool {
        let native = worker.agent_session_id.as_deref();
        self.output_is_in_ledger(&worker.session_id)
            && worker.has_connected_owner()
            && self.is_discarded(&worker.session_id, &worker.worker_epoch, native)
    }
}

#[cfg(test)]
mod tests {
    use super::EpochFence;
    use crate::core::Hub;

    #[test]
    fn a_discarded_native_id_survives_a_controller_restart() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_agent_session_id("s", "agent-1".to_owned());
        hub.prepare_context_reset("s");
        // A fresh generation map, as after a restart, still fences the id.
        hub.inner
            .sessions
            .lock()
            .get_mut("s")
            .unwrap()
            .runtime_epochs = EpochFence::default();
        assert!(!hub.admit_runtime_epoch("s", "old", Some("agent-1")));
        assert!(!hub.admit_runtime_epoch("s", "broker-s", Some("agent-1")));
        assert!(hub.admit_runtime_epoch("s", "new", Some("agent-2")));
        assert!(hub.admit_runtime_epoch("s", "broker-s", None));
        // Fenced for good: a later Clear keeps the id discarded.
        hub.prepare_context_reset("s");
        assert!(!hub.admit_runtime_epoch("s", "old", Some("agent-1")));
    }
}

#[cfg(test)]
#[test]
fn advance_does_not_blocklist_the_retired_native_id() {
    let hub = Hub::new();
    hub.restore_reconciling_runtime(vec![super::runtime_reconciliation_tests::restored_busy(
        "switched",
    )]);
    hub.set_agent_session_id("switched", "retired-native".into());
    hub.push("switched",super::Event::Update{update:serde_json::json!({"sessionUpdate":crate::context_rollover::AGENT_SWITCH_UPDATE})});
    assert!(hub.cleared_native("switched").is_empty());
}

#[cfg(test)]
#[test]
fn hub_native_fence_grows_to_agent_count_and_never_to_previous_list_size() {
    let hub = Hub::new();
    let mut meta = crate::store::fixtures::session("capacity");
    meta.agent_count = 5;
    assert!(hub.project_persisted_session(meta));
    for n in 0..12 {
        hub.record_cleared_native("capacity", Some(format!("native-{n}")));
    }
    assert_eq!(
        hub.cleared_native("capacity"),
        (2..12).map(|n| format!("native-{n}")).collect::<Vec<_>>()
    );
}
