//! The source actor's contribution to an already authorized native fork.
//! Admission, placement, the transcript hold and destination registration
//! remain with their existing owners. This cannot start a worker.
use super::{
    FORK, FORKABLE_PROVIDERS, ForkRecord, ForkRequest, ForkState, MAX_MESSAGE_ID_BYTES, Place,
    Seed, SessionMeta, Status, marked_title, native::destination_matches_native_source,
    same_fork_agent,
};
use crate::{
    core::{
        Envelope, QueuedMessage,
        session_continuation::{home, plan_fork_draft_copies},
    },
    prompt_origin::{DeliveryOrigin, RequestCaller},
    session_context::{NextAgent, StagedAgent},
};
use anyhow::{Context as _, Result, ensure};

/// Read again behind the freeze, before creating the destination. Unknown
/// pins or an unknown worktree writer are not proof that the source is idle.
pub struct Capture<'a> {
    pub source: &'a SessionMeta,
    pub generation: Option<u64>,
    pub pins: Option<u64>,
    pub worktree_free: bool,
    pub queue_empty: bool,
    pub in_flight: bool,
    pub history: &'a [Envelope],
}

impl Capture<'_> {
    /// The caller resolves latest_completed once to an explicit answer.
    pub fn stage(&self, request: &ForkRequest, agent: Option<StagedAgent>) -> Result<ForkRecord> {
        let source = self.source;
        ensure!(
            !source.system
                && !source.closing
                && FORKABLE_PROVIDERS.contains(&source.provider.as_str())
                && self.worktree_free
                && (source.status == Status::Exited || self.pins == Some(0)),
            "source unavailable"
        );
        ensure!(
            crate::managed_calls::valid_id(&request.operation)
                && same_fork_agent(agent.as_ref(), request),
            "invalid fork request"
        );
        let running = matches!(source.status, Status::Starting | Status::Busy);
        if let Some(mid) = &request.message_id {
            ensure!(
                !mid.is_empty() && mid.len() <= MAX_MESSAGE_ID_BYTES,
                "invalid fork message"
            );
        } else {
            ensure!(
                !request.latest_completed && self.queue_empty && !self.in_flight && !running,
                "whole fork requires an idle source"
            );
        }
        let native = source
            .agent_session_id
            .as_ref()
            .filter(|id| !id.is_empty())
            .context("no native thread")?;
        let (before, point) = home::fork_cut(
            &source.id,
            self.history,
            request.message_id.as_deref(),
            running,
        )?;
        Ok(ForkRecord {
            staged_agent: agent,
            source_agent_no: (source.active_agent_no != 1).then_some(source.active_agent_no),
            source_session_id: source.id.clone(),
            source_agent_session_id: native.clone(),
            message_id: request.message_id.clone(),
            point,
            before_seq: Some(before),
            source_context_generation: self.generation,
            config: Some(request.config.clone()),
            operation: request.operation.clone(),
            state: ForkState::Staging,
        })
    }

    /// A retry keeps its original cut, even when the source has more answers.
    pub fn verify(&self, record: &ForkRecord, destination: &SessionMeta) -> Result<()> {
        let source = self.source;
        ensure!(
            record.state == ForkState::Staging
                && self.worktree_free
                && source.id == record.source_session_id
                && destination.id != source.id
                && source.agent_session_id.as_ref() == Some(&record.source_agent_session_id)
                && record.source_context_generation == self.generation
                && record.source_agent_no.unwrap_or(1) == source.active_agent_no
                && source.owner_user_id == destination.owner_user_id
                && destination_matches_native_source(destination, source),
            "the fork source or destination changed"
        );
        Ok(())
    }

    /// Only free drafts, never a queue or a first prompt.
    pub fn seed(
        &self,
        record: &ForkRecord,
        selection: &NextAgent,
        caller: &RequestCaller,
        free: Vec<QueuedMessage>,
        mint: impl FnMut() -> String,
    ) -> Result<Seed> {
        let source = self.source;
        let (machine, runtime, project) = super::placement(source).map_err(anyhow::Error::msg)?;
        ensure!(
            record.source_session_id == source.id
                && record.state == ForkState::Staging
                && selection.provider == source.provider
                && selection.provider_account_id == source.provider_account_id
                && selection.machine_id == machine
                && selection.runtime_machine_id == runtime
                && selection.cwd == project,
            "fork placement changed"
        );
        Ok(Seed {
            title: Some(marked_title(&source.title, FORK)),
            inherit: Some(Box::new((source.clone(), selection.clone()))),
            preferences: record.config.clone().unwrap_or_default(),
            by_owner: caller.is_person(),
            drafts: plan_fork_draft_copies(
                free,
                &source.id,
                &DeliveryOrigin::from_caller(caller),
                mint,
            ),
            place: Place::Actor,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::{Event, Hub, SessionOrigin},
        matrix_session_rules::{Now, fork::Command},
    };
    use serde_json::json;

    #[test]
    fn fork_home_checks_the_frozen_source_and_never_reactivates_a_settled_fork() -> Result<()> {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "claude-code".into(),
            "/tmp".into(),
            "title".into(),
            SessionOrigin::Api,
            false,
        );
        let mut source = hub.session_info("s").unwrap().meta;
        source.status = Status::Exited;
        source.agent_session_id = Some("native".into());
        let mut target = source.clone();
        target.id = "d".into();
        target.agent_session_id = None;
        let event = |seq, kind: &str| Envelope {
            session_id: "s".into(),
            seq,
            cmid: None,
            event: Event::Update {
                update: json!({"sessionUpdate":kind,"messageId":"answer"}),
            },
        };
        let log = [
            event(1, "agent_message_chunk"),
            event(2, "user_message_chunk"),
        ];
        let mut capture = Capture {
            source: &source,
            generation: Some(4),
            pins: None,
            worktree_free: true,
            queue_empty: false,
            in_flight: true,
            history: &log,
        };
        let mut request: ForkRequest = serde_json::from_value(json!({"operation":"fork-1"}))?;
        assert!(capture.stage(&request, None).is_err());
        request.message_id = Some("answer".into());
        let mut record = capture.stage(&request, None)?;
        assert_eq!(record.before_seq, Some(2));
        assert!(record.pending(false).is_none());
        capture.verify(&record, &target)?;
        capture.generation = Some(5);
        assert!(capture.verify(&record, &target).is_err());
        capture.generation = Some(4);
        target.machine_id.push('x');
        assert!(capture.verify(&record, &target).is_err());
        let now = Now::from_unix_ms(1);
        assert!(record.apply(Command::Activate, now));
        assert!(record.pending(false).is_some());
        assert!(record.pending(true).is_none());
        assert!(record.apply(Command::ThreadCreated, now));
        assert!(!record.apply(Command::Activate, now));
        assert!(record.pending(false).is_none());
        Ok(())
    }
}
