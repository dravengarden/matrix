//! Durable lineage and one-shot native fork intent of a forked session.
//!
//! `session_fork:<destination>` names the source and, until the destination's
//! native thread exists, the source thread to fork. It is both the receipt of
//! the creating operation and the `forked_from` mark of the session list.
use super::rule_inputs::{rule_now, rule_row, rule_rows};
use super::session_parent::RestoredMarks;
use super::{Hub, settings_keys};
use crate::agent_model::{Event, Status};
pub use crate::matrix_session_rules::fork::State as ForkState;
use crate::matrix_session_rules::fork::{Command, Fork};
use crate::matrix_session_rules::transcript;
pub use crate::matrix_session_rules::transcript::ForkPoint;
use crate::matrix_session_rules::{Rules, settled};
use serde::{Deserialize, Serialize};

/// `sessionUpdate` of the first event of a forked session. It counts as
/// context for the resume rule: the forked native thread holds history.
pub const FORK_ORIGIN_UPDATE: &str = "cowboy_fork_origin";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForkRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_agent: Option<crate::session_context::StagedAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_agent_no: Option<u32>,
    pub source_session_id: String,
    pub source_agent_session_id: String,
    /// The message the caller asked to fork from; `None` asked for all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// The answer the native fork ends at. A whole fork pins the source's last
    /// answer at admission, so later source turns never leak into it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    /// Exclusive cutoff captured at admission so setup replay reuses the
    /// exact prefix instead of recapturing a newer source state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_seq: Option<u64>,
    /// Source context generation captured at admission so staging resume can
    /// verify the source did not clear or roll over before setup committed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_context_generation: Option<u64>,
    /// Requested config overrides captured at admission so staging retries can
    /// detect mismatched request parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<serde_json::Map<String, serde_json::Value>>,
    /// Caller operation that created this destination; a retry with the same
    /// operation and request observes this destination instead of forking twice.
    pub operation: String,
    pub state: ForkState,
}

fn key(destination: &str) -> String {
    format!("{}{destination}", settings_keys::SESSION_FORK_PREFIX)
}

pub(super) fn is_fork_origin(update: &serde_json::Value) -> bool {
    update
        .get("sessionUpdate")
        .and_then(serde_json::Value::as_str)
        == Some(FORK_ORIGIN_UPDATE)
}

impl Hub {
    /// Locate a Provider message ID in the source's loaded transcript.
    #[must_use]
    pub fn fork_point(&self, source: &str, message_id: &str) -> ForkPoint {
        let sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get(source) else {
            return ForkPoint::Missing;
        };
        transcript::fork_point(
            &rule_rows(&session.log),
            message_id,
            session.reached_start,
            session.meta.status == Status::Busy,
        )
    }

    /// The answer that ended the newest finished turn, so a fork can start
    /// beside a running turn. While the agent works, its answers so far are
    /// not a fork point, so the walk starts behind the running turn's prompt.
    #[must_use]
    pub fn last_completed_answer_id(&self, source: &str) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(source)?;
        let running = matches!(session.meta.status, Status::Busy | Status::Starting);
        transcript::last_answer(session.log.iter().map(rule_row), running).map(str::to_owned)
    }

    /// The source's newest answer in its current context, if the agent named it.
    #[must_use]
    pub fn last_answer_id(&self, source: &str) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(source)?;
        transcript::last_answer(session.log.iter().map(rule_row), false).map(str::to_owned)
    }

    #[must_use]
    pub fn session_fork(&self, destination: &str) -> Option<ForkRecord> {
        self.setting(&key(destination))
            .and_then(|value| serde_json::from_value(value).ok())
    }

    /// The destination `source` already created or staged for `operation`,
    /// scanning fork settings directly so a staging intent survives even if the
    /// destination session was never inserted before a crash.
    #[must_use]
    pub fn fork_by_operation(&self, source: &str, operation: &str) -> Option<(String, ForkRecord)> {
        let settings = self.inner.settings.lock();
        let mut matches: Vec<(String, ForkRecord)> = settings
            .iter()
            .filter_map(|(k, v)| {
                let destination = k.strip_prefix(settings_keys::SESSION_FORK_PREFIX)?;
                let record: ForkRecord = serde_json::from_value(v.clone()).ok()?;
                (record.source_session_id == source && record.operation == operation)
                    .then_some((destination.to_owned(), record))
            })
            .collect();
        matches.sort_by(|a, b| a.0.cmp(&b.0));
        matches.into_iter().next()
    }

    /// Return `(source_session_id, before_seq)` pairs for all staging native
    /// fork settings so startup restores freeze floors before any new events.
    #[must_use]
    pub fn staging_fork_freeze_floors(&self) -> Vec<(String, u64)> {
        let settings = self.inner.settings.lock();
        settings
            .iter()
            .filter_map(|(k, v)| {
                k.strip_prefix(settings_keys::SESSION_FORK_PREFIX)?;
                let record: ForkRecord = serde_json::from_value(v.clone()).ok()?;
                let before = record.before_seq.filter(|&seq| seq > 0)?;
                record
                    .state
                    .holds_launch()
                    .then_some((record.source_session_id, before))
            })
            .collect()
    }

    /// Record a reserved destination before it is created, so its workspace
    /// preparation already sees the fork base.
    pub fn stage_fork(&self, destination: &str, record: &ForkRecord) {
        self.set_setting(
            key(destination),
            serde_json::to_value(record).expect("fork record serializes"),
        );
        if let Some(session) = self.inner.sessions.lock().get_mut(destination) {
            session.native_fork_staging = record.state.holds_launch();
        }
    }

    /// Discard a staged fork whose destination was never created.
    pub fn unstage_fork(&self, destination: &str) {
        if self.session_info(destination).is_none() && self.setting(&key(destination)).is_some() {
            self.set_setting(key(destination), serde_json::Value::Null);
        }
        if let Some(session) = self.inner.sessions.lock().get_mut(destination) {
            session.native_fork_staging = false;
        }
    }

    /// Open the created destination's transcript with the fork marker before
    /// its first worker launch.
    pub fn open_fork(&self, destination: &str, record: &ForkRecord, source_title: &str) {
        self.set_forked_from(destination, Some(record.source_session_id.clone()));
        let already_marked = self
            .inner
            .sessions
            .lock()
            .get(destination)
            .is_some_and(|session| {
                session.log.iter().any(
                    |env| matches!(&env.event, Event::Update { update } if is_fork_origin(update)),
                )
            });
        if !already_marked {
            self.push(
                destination,
                Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": FORK_ORIGIN_UPDATE,
                        "sourceSessionId": record.source_session_id,
                        "sourceTitle": source_title,
                        "messageId": record.message_id,
                    }),
                },
            );
        }
    }

    /// True while a native fork destination is still finishing mandatory setup
    /// (lineage edge, settings, placement) and must not be launched yet.
    #[must_use]
    pub fn native_fork_staging(&self, destination: &str) -> bool {
        self.session_fork(destination)
            .is_some_and(|record| record.state.holds_launch())
    }

    /// Mark a staging native fork ready for launch once mandatory setup is durable.
    pub fn activate_native_fork(&self, destination: &str) {
        self.settle_fork(destination, Command::Activate);
        if let Some(session) = self.inner.sessions.lock().get_mut(destination) {
            session.native_fork_staging = false;
        }
        self.try_drain(destination);
    }

    pub(super) fn native_fork_pending(&self, destination: &str) -> bool {
        self.session_fork(destination)
            .is_some_and(|record| record.state == ForkState::Pending)
    }

    /// The fork's own thread exists and has not been cleared since.
    pub(super) fn native_fork_settled(&self, destination: &str) -> bool {
        self.session_fork(destination)
            .is_some_and(|record| record.state == ForkState::Forked)
    }

    pub(super) fn discard_native_fork(&self, destination: &str) {
        self.settle_fork(destination, Command::Discard);
    }

    /// Keep the lineage but never fork this destination.
    pub fn refuse_native_fork(&self, destination: &str) {
        self.settle_fork(destination, Command::Refuse);
    }

    fn settle_fork(&self, destination: &str, command: Command) {
        let Some(mut record) = self.session_fork(destination) else {
            return;
        };
        let changed = record.apply(command, rule_now());
        let holds_launch = record.state.holds_launch();
        if changed {
            self.set_setting(
                key(destination),
                serde_json::to_value(record).expect("fork record serializes"),
            );
        }
        if let Some(session) = self.inner.sessions.lock().get_mut(destination) {
            session.native_fork_staging = holds_launch;
        }
    }

    /// The fork the destination's next worker must perform, if it has no
    /// native thread yet.
    #[must_use]
    pub fn pending_native_fork(
        &self,
        destination: &str,
    ) -> Option<crate::runtime_wire::NativeFork> {
        let record = self.session_fork(destination)?;
        let has_thread = self
            .inner
            .sessions
            .lock()
            .get(destination)
            .is_some_and(|session| session.meta.agent_session_id.is_some());
        record.pending(has_thread)
    }

    /// The destination now has its own thread: later launches resume it.
    pub(super) fn settle_native_fork(&self, destination: &str) {
        if self.native_fork_pending(destination) {
            self.settle_fork(destination, Command::ThreadCreated);
        }
    }

    /// Project persisted fork marks after settings and sessions load.
    pub fn restore_forks(&self) {
        let marks = self
            .session_list()
            .into_iter()
            .filter_map(|meta| {
                let mut mark = RestoredMarks::new(&meta.id);
                mark.forked_from = Some(self.session_fork(&meta.id)?.source_session_id);
                Some(mark)
            })
            .collect();
        self.place_restored_marks(marks);
    }
}

impl ForkRecord {
    /// Replay of setup, Clear or a native thread report changes only the
    /// receipt. Worker admission is a separate decision by the caller.
    pub fn apply(&mut self, command: Command, now: crate::matrix_session_rules::Now) -> bool {
        let outcome = settled(Fork::decide(&self.state, command, now));
        self.state = outcome.state;
        !outcome.events.is_empty()
    }

    pub fn pending(&self, has_thread: bool) -> Option<crate::runtime_wire::NativeFork> {
        self.state
            .forks_on_launch(has_thread)
            .then(|| crate::runtime_wire::NativeFork {
                agent_session_id: self.source_agent_session_id.clone(),
                message_id: self.point.clone().or_else(|| self.message_id.clone()),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{SessionOrigin, SessionRegistration};

    fn session(hub: &Hub, id: &str) {
        hub.create_session(SessionRegistration {
            id: id.to_owned(),
            provider: "claude-code".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".to_owned(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".to_owned(),
            title: id.to_owned(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
    }

    fn record(message_id: Option<&str>) -> ForkRecord {
        ForkRecord {
            staged_agent: None,
            source_agent_no: None,
            source_session_id: "source".to_owned(),
            source_agent_session_id: "native-source".to_owned(),
            message_id: message_id.map(str::to_owned),
            point: None,
            before_seq: None,
            source_context_generation: None,
            config: None,
            operation: "op-1".to_owned(),
            state: ForkState::Pending,
        }
    }

    #[test]
    fn a_pending_fork_launches_once_and_its_thread_resumes_before_a_prompt() {
        let hub = Hub::new();
        session(&hub, "source");
        session(&hub, "fork");
        hub.stage_fork("fork", &record(Some("msg-1")));
        hub.open_fork("fork", &record(Some("msg-1")), "Source");

        assert_eq!(
            hub.pending_native_fork("fork"),
            Some(crate::runtime_wire::NativeFork {
                agent_session_id: "native-source".to_owned(),
                message_id: Some("msg-1".to_owned()),
            })
        );
        assert_eq!(hub.agent_session_id_for_resume("fork"), None);
        assert_eq!(
            hub.session_info("fork")
                .unwrap()
                .meta
                .forked_from
                .as_deref(),
            Some("source")
        );

        hub.set_agent_session_id("fork", "native-fork".to_owned());
        assert_eq!(hub.pending_native_fork("fork"), None);
        assert_eq!(hub.session_fork("fork").unwrap().state, ForkState::Forked);
        // The marker is context: the forked thread resumes with no prompt yet.
        assert_eq!(
            hub.agent_session_id_for_resume("fork").as_deref(),
            Some("native-fork")
        );
    }

    fn chunk(hub: &Hub, kind: &str, message_id: Option<&str>) {
        hub.push(
            "source",
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": kind,
                    "messageId": message_id,
                    "content": {"type": "text", "text": "x"},
                }),
            },
        );
    }

    #[test]
    fn a_renewal_ends_the_native_context_answers_can_fork_from() {
        let hub = Hub::new();
        session(&hub, "source");
        hub.set_status("source", crate::agent_model::Status::Running, None);
        chunk(&hub, "user_message_chunk", None);
        chunk(&hub, "agent_message_chunk", Some("old"));
        chunk(&hub, "user_message_chunk", None);
        assert_eq!(hub.fork_point("source", "old"), ForkPoint::Completed);
        assert!(hub.context_has_user_message("source"));
        assert!(hub.mark_context_rolled_over("source", 0, 1, 2).is_some());
        assert_eq!(hub.fork_point("source", "old"), ForkPoint::Missing);
        assert_eq!(hub.last_answer_id("source"), None);
        assert!(!hub.context_has_user_message("source"));
        chunk(&hub, "user_message_chunk", None);
        chunk(&hub, "agent_message_chunk", Some("new"));
        assert!(hub.context_has_user_message("source"));
        assert_eq!(hub.last_answer_id("source").as_deref(), Some("new"));
    }

    #[test]
    fn only_the_last_answer_of_an_ended_turn_is_a_fork_point() {
        let hub = Hub::new();
        session(&hub, "source");
        hub.set_status("source", crate::agent_model::Status::Running, None);
        chunk(&hub, "user_message_chunk", None);
        chunk(&hub, "agent_message_chunk", Some("a1"));
        chunk(&hub, "tool_call", None);
        chunk(&hub, "agent_message_chunk", Some("a2"));
        chunk(&hub, "agent_message_chunk", Some("a2"));
        chunk(&hub, "user_message_chunk", None);
        chunk(&hub, "agent_message_chunk", Some("b1"));
        hub.push(
            "source",
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "_meta": {"cowboyDelivery": "current_turn"},
                    "content": {"type": "text", "text": "steer"},
                }),
            },
        );
        chunk(&hub, "agent_message_chunk", Some("b2"));
        assert_eq!(hub.fork_point("source", "b1"), ForkPoint::NotTurnFinal);
        assert_eq!(hub.fork_point("source", "a1"), ForkPoint::NotTurnFinal);
        assert_eq!(hub.fork_point("source", "a2"), ForkPoint::Completed);
        assert_eq!(hub.fork_point("source", "zz"), ForkPoint::Missing);
        assert_eq!(hub.fork_point("source", "b2"), ForkPoint::Completed);
        hub.set_status("source", crate::agent_model::Status::Busy, None);
        assert_eq!(hub.fork_point("source", "b2"), ForkPoint::Running);
        assert_eq!(hub.fork_point("source", "a2"), ForkPoint::Completed);
        // A running turn's answers do not count; a steer does not end a turn.
        assert_eq!(
            hub.last_completed_answer_id("source").as_deref(),
            Some("a2")
        );
        hub.set_status("source", crate::agent_model::Status::Running, None);
        assert_eq!(
            hub.last_completed_answer_id("source").as_deref(),
            Some("b2")
        );
        assert_eq!(hub.last_completed_answer_id("missing"), None);
    }

    #[test]
    fn clearing_a_fork_discards_its_source_before_and_after_the_first_launch() {
        let hub = Hub::new();
        session(&hub, "source");
        session(&hub, "fork");
        hub.stage_fork("fork", &record(None));
        hub.prepare_context_reset("fork");
        hub.mark_context_cleared("fork");
        assert_eq!(hub.pending_native_fork("fork"), None);
        assert_eq!(
            hub.session_fork("fork").unwrap().state,
            ForkState::Discarded
        );
        // A fresh thread after the clear is not resumable before a prompt.
        hub.set_agent_session_id("fork", "fresh".to_owned());
        assert_eq!(hub.agent_session_id_for_resume("fork"), None);

        session(&hub, "fork-2");
        hub.stage_fork("fork-2", &record(None));
        hub.set_agent_session_id("fork-2", "native-fork".to_owned());
        assert_eq!(
            hub.agent_session_id_for_resume("fork-2").as_deref(),
            Some("native-fork")
        );
        hub.prepare_context_reset("fork-2");
        hub.mark_context_cleared("fork-2");
        hub.set_agent_session_id("fork-2", "fresh".to_owned());
        assert_eq!(hub.agent_session_id_for_resume("fork-2"), None);
    }

    #[test]
    fn a_fork_without_its_marker_still_resumes_its_thread() {
        let hub = Hub::new();
        session(&hub, "source");
        session(&hub, "fork");
        hub.stage_fork("fork", &record(None));
        hub.set_agent_session_id("fork", "native-fork".to_owned());
        assert_eq!(
            hub.agent_session_id_for_resume("fork").as_deref(),
            Some("native-fork")
        );
    }

    #[test]
    fn a_refused_fork_never_launches_its_source() {
        let hub = Hub::new();
        session(&hub, "source");
        session(&hub, "fork");
        hub.stage_fork("fork", &record(None));
        hub.refuse_native_fork("fork");
        assert_eq!(hub.pending_native_fork("fork"), None);
    }

    #[test]
    fn an_operation_names_its_destination() {
        let hub = Hub::new();
        session(&hub, "source");
        session(&hub, "fork");
        hub.stage_fork("fork", &record(None));
        assert_eq!(
            hub.fork_by_operation("source", "op-1").map(|(id, _)| id),
            Some("fork".to_owned())
        );
        assert_eq!(hub.fork_by_operation("source", "op-2"), None);
        assert_eq!(hub.fork_by_operation("other", "op-1"), None);
    }

    #[test]
    fn activate_native_fork_clears_staging_flag_and_wakes_queued_prompt() {
        let hub = Hub::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        hub.set_dispatch_tx(tx);
        session(&hub, "source");
        let mut rec = record(None);
        rec.state = ForkState::Staging;
        hub.stage_fork("fork-staged", &rec);
        session(&hub, "fork-staged");
        hub.set_status("fork-staged", crate::agent_model::Status::Running, None);
        hub.submit(
            "fork-staged",
            "hello after promotion".into(),
            vec![],
            Some("cmid-1".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(
            rx.try_recv().is_err(),
            "staging fork must not dispatch before activation"
        );
        hub.activate_native_fork("fork-staged");
        let dispatched = rx
            .try_recv()
            .expect("activate_native_fork must clear staging flag and wake queued prompt");
        assert_eq!(dispatched.session_id, "fork-staged");
        assert_eq!(dispatched.cmid.as_deref(), Some("cmid-1"));
    }

    #[test]
    fn fork_by_operation_finds_staging_intent_without_registered_destination() {
        let hub = Hub::new();
        session(&hub, "source");
        let mut rec = record(None);
        rec.state = ForkState::Staging;
        rec.before_seq = Some(9);
        hub.stage_fork("sess-ghost", &rec);
        assert!(hub.session_info("sess-ghost").is_none());
        let found = hub.fork_by_operation("source", "op-1");
        assert_eq!(
            found.as_ref().map(|(id, r)| (id.as_str(), r.state.clone())),
            Some(("sess-ghost", ForkState::Staging))
        );
        assert_eq!(
            hub.staging_fork_freeze_floors(),
            vec![("source".to_owned(), 9)]
        );
    }

    #[test]
    fn finishing_setup_never_revives_a_cleared_or_refused_fork() {
        let hub = Hub::new();
        session(&hub, "source");
        for (id, refused) in [("cleared", false), ("refused", true)] {
            session(&hub, id);
            let mut staged = record(None);
            staged.state = ForkState::Staging;
            hub.stage_fork(id, &staged);
            if refused {
                hub.refuse_native_fork(id);
            } else {
                hub.prepare_context_reset(id);
            }
            hub.activate_native_fork(id);
            assert_eq!(hub.pending_native_fork(id), None, "{id}");
        }
    }
}
