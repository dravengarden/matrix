use super::*;

pub(super) async fn lines(state: &AppState, target: &str) -> (Option<String>, Option<String>) {
    tokio::join!(line(state, target), reviews_line(state, target))
}

pub(super) async fn line(state: &AppState, target: &str) -> Option<String> {
    let subagents = subagent_count(&state.hub, state.store.as_ref(), target);
    let drafts = state.hub.pending_scheduled_drafts(target);
    let Some(store) = state.store.as_ref() else {
        return format_line([("subagent", subagents.await), ("scheduled draft", drafts)]);
    };
    let (calls, commands, workflows, wakeups, subagents) = tokio::join!(
        store.managed_call_counts(target),
        store.active_or_unconfirmed_background_commands_for_session(target),
        store.list_workflows(target),
        store.load_wakeups(),
        subagents,
    );
    format_line([
        ("call", calls.map_or(0, |(active, _)| active as usize)),
        (
            "command",
            commands.map_or(0, |rows| {
                rows.iter().filter(|row| !row.state.is_terminal()).count()
            }),
        ),
        ("subagent", subagents),
        (
            "workflow",
            workflows.map_or(0, |rows| {
                rows.iter().filter(|row| !row.state.is_terminal()).count()
            }),
        ),
        (
            "scheduled wakeup",
            match state.hub.actor_view(target) {
                Some(view) => usize::from(view.wakeup.is_some()),
                None => wakeups.map_or(0, |rows| {
                    rows.iter()
                        .filter(|(session, _, _)| session == target)
                        .count()
                }),
            },
        ),
        ("scheduled draft", drafts),
    ])
}

/// Pure DB-only summary of active agent-presented pins requesting human
/// review/feedback on the target session. Never touches Machine worktrees or
/// runs evaluators on the notice hot path.
pub(in crate::server) async fn reviews_line(state: &AppState, target: &str) -> Option<String> {
    let store = state.store.as_ref()?;
    let owner = state
        .hub
        .session_info(target)
        .and_then(|info| info.meta.owner_user_id)?;
    let docs = store
        .list_session_pending_feedback_docs(&owner, target)
        .await
        .ok()?;
    if docs.is_empty() {
        return None;
    }
    let items: Vec<String> = docs
        .iter()
        .take(4)
        .map(|doc| {
            let mut label = format!("{} ({})", doc.id, doc.title);
            if let Some(digest) = &doc.spec_digest {
                let short = &digest[..digest.len().min(19)];
                label.push_str(&format!(" [{short}…]"));
            }
            label
        })
        .collect();
    let suffix = if docs.len() > 4 {
        format!(" (+{} more)", docs.len() - 4)
    } else {
        String::new()
    };
    Some(format!(
        "Pending review docs awaiting human feedback: {}{}.",
        items.join(", "),
        suffix
    ))
}

async fn subagent_count(hub: &Hub, store: Option<&Store>, target: &str) -> usize {
    let (observed, durable) = tokio::join!(
        super::super::background_tasks::subagent_state(hub, store, target, None),
        async {
            match store {
                Some(store) => store
                    .list_subagent_sessions(target)
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            }
        },
    );
    let anchored = observed
        .as_ref()
        .and_then(|view| view["items"].as_array())
        .into_iter()
        .flatten()
        .map(|item| &item["update"])
        .filter(|update| !matches!(update["state"].as_str(), Some("failed" | "killed")))
        .filter_map(|update| update["sessionId"].as_str());
    count_children(
        anchored,
        durable
            .iter()
            .map(|row| (row.subagent_id.as_str(), row.state.is_active())),
    )
}

fn count_children<'a>(
    anchors: impl Iterator<Item = &'a str>,
    durable: impl Iterator<Item = (&'a str, bool)>,
) -> usize {
    let mut children: std::collections::HashMap<_, _> = anchors.map(|id| (id, true)).collect();
    children.extend(durable);
    children.values().filter(|active| **active).count()
}

fn format_line(counts: impl IntoIterator<Item = (&'static str, usize)>) -> Option<String> {
    let items: Vec<_> = counts
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(label, count)| format!("{count} {label}{}", if count == 1 { "" } else { "s" }))
        .collect();
    (!items.is_empty()).then(|| format!(
        "Executor still has {} pending; it may continue on its own. Send a notify:true follow-up if you need its final result.",
        items.join(" and "),
    ))
}

// A delegation's initial prompt still has an ordinary durable TurnEnd. The
// goal can own more native turns without another prompt command. Read their
// metadata and real assistant chunks, not fabricated prompt ledger events.
// Keep a cursor for live polls; recovery reconstructs the same evidence.
use crate::agent_model::TurnUsage;
use crate::core::Envelope;
use crate::runtime_wire::delegation_goal::{
    GoalReply, GoalStatus, GoalTurnPhase, goal_status, goal_turn, is_creation_prompt,
    terminal_delegation_status,
};
use std::collections::HashSet;

pub(super) struct GoalWatch {
    enabled: bool,
    replay: Option<GoalReplay>,
    pending: bool,
}

impl GoalWatch {
    pub(super) fn new(state: &AppState, record: &PeerWatch) -> Self {
        let enabled = record.kind == "create"
            && gate::delegation(
                &state.hub,
                &record.sender,
                record.owner.as_deref(),
                &record.target,
            )
            .is_some_and(|(provider, setting)| {
                provider == "codex" && setting["goal_mode"] != false
            });
        Self::enabled(enabled)
    }

    /// The authenticated prompt-progress route has no planner argument.
    /// Only the exact creation prompt of a goal-enabled executor uses the
    /// same evidence as its completion watch.
    pub(super) fn for_prompt(state: &AppState, target: &str, prompt: &str) -> Self {
        let initial = is_creation_prompt(target, Some(prompt));
        let enabled = initial
            && state
                .hub
                .session_info(target)
                .is_some_and(|info| info.meta.provider == "codex")
            && state
                .hub
                .setting(&format!(
                    "{}{target}",
                    crate::core::settings_keys::DELEGATION_TASK_PREFIX
                ))
                .is_some_and(|setting| setting["goal_mode"] != false);
        Self::enabled(enabled)
    }

    fn enabled(enabled: bool) -> Self {
        Self {
            enabled,
            replay: None,
            pending: false,
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.pending
    }

    pub(super) async fn resolve(
        &mut self,
        state: &AppState,
        record: &PeerWatch,
    ) -> anyhow::Result<ResolvedProgress> {
        self.resolve_prompt(state, &record.target, &record.prompt)
            .await
    }

    pub(super) async fn resolve_prompt(
        &mut self,
        state: &AppState,
        target: &str,
        prompt: &str,
    ) -> anyhow::Result<ResolvedProgress> {
        if !self.enabled {
            return resolve_prompt_progress(state, target, prompt).await;
        }
        let generation = state.hub.context_generation(target);
        if self
            .replay
            .as_ref()
            .is_some_and(|replay| replay.generation != generation)
        {
            // Clear or renewal retired the watched context.
            self.replay = None;
            self.pending = false;
        }
        if self.replay.is_none() {
            let initial = resolve_prompt_progress(state, target, prompt).await?;
            let PromptProgress::Finished { echo_seq, .. } = initial.progress else {
                return Ok(initial);
            };
            self.replay = Some(GoalReplay::new(echo_seq, generation, initial));
        }
        let replay = self.replay.as_mut().expect("finished prompt replay");
        if state.hub.status(target).is_none() {
            return Ok(PromptProgress::Gone.into());
        }
        let current = replay
            .refresh(&state.hub, state.store.as_ref(), target)
            .await?;
        let Some(status) = state.hub.status(target) else {
            return Ok(PromptProgress::Gone.into());
        };
        self.pending = current.pending();
        Ok(current.resolved(status))
    }
}

#[derive(Clone, Default)]
struct TurnProjection {
    reply: GoalReply,
    tool_ids: HashSet<String>,
    anonymous_tools: u32,
    dirty: bool,
}

impl TurnProjection {
    fn observe(&mut self, update: &Value) {
        self.reply.observe(update);
        self.dirty |= update["sessionUpdate"] == "agent_message_chunk";
        if matches!(
            update["sessionUpdate"].as_str(),
            Some("tool_call" | "tool_call_update")
        ) {
            self.dirty = true;
            if let Some(id) = update["toolCallId"].as_str().filter(|id| !id.is_empty()) {
                self.tool_ids.insert(id.to_owned());
            } else if update["sessionUpdate"] == "tool_call" {
                self.anonymous_tools = self.anonymous_tools.saturating_add(1);
            }
        }
    }

    fn finish(&mut self, usage: Option<TurnUsage>) -> TurnSummary {
        let mut turn = std::mem::take(self);
        TurnSummary {
            final_text: turn.reply.take_text(),
            tool_calls: turn
                .anonymous_tools
                .saturating_add(u32::try_from(turn.tool_ids.len()).unwrap_or(u32::MAX)),
            usage,
        }
    }
}

#[derive(Clone)]
struct GoalReplay {
    echo_seq: u64,
    cursor: u64,
    generation: Option<u64>,
    initial: ResolvedProgress,
    saw_metadata: bool,
    status: Option<GoalStatus>,
    native_turn: Option<String>,
    last_native_turn: Option<String>,
    /// The ACP prompt response still has the real ledger TurnEnd, but its
    /// native completion marker precedes that response. Don't count it twice.
    native_boundaries: u32,
    prompt_end: bool,
    sealed: bool,
    turn: TurnProjection,
    last: Option<(String, TurnSummary)>,
}

impl GoalReplay {
    fn new(echo_seq: u64, generation: Option<u64>, initial: ResolvedProgress) -> Self {
        Self {
            echo_seq,
            cursor: echo_seq,
            generation,
            initial,
            saw_metadata: false,
            status: None,
            native_turn: None,
            last_native_turn: None,
            native_boundaries: 0,
            prompt_end: false,
            sealed: false,
            turn: TurnProjection::default(),
            last: None,
        }
    }

    fn pending(&self) -> bool {
        self.saw_metadata
            && !self.sealed
            && (self.status == Some(GoalStatus::Active) || self.native_turn.is_some())
    }

    fn seal_if_settled(&mut self) {
        if self.native_turn.is_none()
            && let Some((_, summary)) = self.last.as_ref()
            && (self.status != Some(GoalStatus::Active)
                || terminal_delegation_status(&summary.final_text).is_some())
        {
            self.sealed = true;
        }
    }

    fn observe(&mut self, event: &Event) {
        // A terminal boundary is immutable even if another prompt later sets
        // a different goal. Still take the first real prompt's usage if it
        // follows the native completion marker.
        if self.sealed && (self.prompt_end || !matches!(event, Event::TurnEnd { .. })) {
            return;
        }
        match event {
            Event::Update { update } => self.observe_update(update),
            Event::TurnEnd { stop_reason, usage } => {
                if self.native_boundaries == 0 {
                    self.last = Some((stop_reason.clone(), self.turn.finish(*usage)));
                } else if self.native_boundaries == 1
                    && let Some((reason, summary)) = self.last.as_mut()
                {
                    // The real ACP response is authoritative for its own
                    // native turn (including errors and cancellation).
                    reason.clone_from(stop_reason);
                    summary.usage = *usage;
                }
                self.native_boundaries = 0;
                self.prompt_end = true;
                self.seal_if_settled();
            }
            _ => {}
        }
    }

    // Canonical hot/durable message rows are coalesced in place. Do not
    // advance a live cursor past an unfinished reply that may grow at its
    // old seq. Native completion markers (durable goal updates) also end
    // the reducer's text slot.
    fn checkpointable(&self) -> bool {
        self.prompt_end && (self.sealed || (self.native_turn.is_none() && !self.turn.dirty))
    }

    fn advance(&mut self, seq: u64, event: &Event, checkpoint: &mut Option<Self>) {
        self.observe(event);
        self.cursor = seq;
        let boundary = matches!(event, Event::TurnEnd { .. })
            || matches!(event, Event::Update { update } if goal_turn(update).is_some());
        if boundary && self.checkpointable() {
            *checkpoint = Some(self.clone());
        }
    }

    fn observe_update(&mut self, update: &Value) {
        self.turn.observe(update);
        if let Some(status) = goal_status(update) {
            self.saw_metadata = true;
            self.status = Some(status);
            // A status update delivered immediately before its turn marker
            // is not a reason to substitute the previous turn's reply.
            self.seal_if_settled();
        }
        let Some(turn) = goal_turn(update) else {
            return;
        };
        self.saw_metadata = true;
        match turn.phase {
            GoalTurnPhase::Started => {
                if self.native_turn.as_deref() != Some(&turn.turn_id) {
                    self.turn = TurnProjection::default();
                    self.native_turn = Some(turn.turn_id);
                }
            }
            GoalTurnPhase::Completed => {
                if self.last_native_turn.as_deref() == Some(&turn.turn_id)
                    || self
                        .native_turn
                        .as_deref()
                        .is_some_and(|id| id != turn.turn_id)
                {
                    return;
                }
                self.native_turn = None;
                self.last_native_turn = Some(turn.turn_id);
                self.native_boundaries = self.native_boundaries.saturating_add(1);
                self.last = Some((
                    turn.stop_reason.unwrap_or_else(|| "end_turn".into()),
                    self.turn.finish(None),
                ));
                self.seal_if_settled();
            }
        }
    }

    fn resolved(&self, worker_status: Status) -> ResolvedProgress {
        if self.pending() {
            // An active goal is not an excuse to keep a dead worker's watch
            // open for a day. Recovery first gives a reconciling Machine its
            // existing settlement window.
            return if matches!(
                worker_status,
                Status::Crashed | Status::Exited | Status::Interrupted
            ) {
                PromptProgress::Stopped(worker_status).into()
            } else {
                PromptProgress::Running.into()
            };
        }
        if self.saw_metadata
            && let Some((stop_reason, summary)) = self.last.as_ref()
        {
            return ResolvedProgress {
                progress: PromptProgress::Finished {
                    stop_reason: stop_reason.clone(),
                    echo_seq: self.echo_seq,
                },
                summary: Some(summary.clone()),
            };
        }
        // Retained adapters do not publish goal metadata. Keep their ordinary
        // prompt result, including the existing durable refusal evidence.
        self.initial.clone()
    }

    async fn refresh(
        &mut self,
        hub: &Hub,
        store: Option<&Store>,
        target: &str,
    ) -> anyhow::Result<Self> {
        let through = hub
            .next_event_seq(target)
            .ok_or_else(|| anyhow::anyhow!("goal session unavailable"))?;
        if self.sealed && self.prompt_end || through <= self.cursor.saturating_add(1) {
            return Ok(self.clone());
        }
        let mut next = self.clone();
        let mut checkpoint = None;
        if let Some(pages) = hot_goal_pages(hub, target, self.cursor, through) {
            for page in pages.into_iter().rev() {
                for entry in page.iter().filter(|entry| entry.seq > self.cursor) {
                    next.advance(entry.seq, &entry.event, &mut checkpoint);
                }
            }
        } else {
            let store =
                store.ok_or_else(|| anyhow::anyhow!("goal evidence is outside the hot window"))?;
            flush_prompt_evidence(hub, target).await?;
            next.read_durable(store, target, through, &mut checkpoint)
                .await?;
        }
        if hub.context_generation(target) != self.generation {
            anyhow::bail!("goal context changed during evidence read");
        }
        if next.checkpointable() {
            next.cursor = through.saturating_sub(1);
            *self = next.clone();
        } else if let Some(checkpoint) = checkpoint {
            *self = checkpoint;
        }
        Ok(next)
    }

    async fn read_durable(
        &mut self,
        store: &Store,
        target: &str,
        through: u64,
        checkpoint: &mut Option<Self>,
    ) -> anyhow::Result<()> {
        // Read oldest first without allocating every large tool result or
        // replaying an old prompt across each two-second poll.
        let mut after = i64::try_from(self.cursor)?;
        'pages: loop {
            let rows = store
                .durable_session_events_after(target, after, 256)
                .await?;
            if rows.is_empty() {
                break;
            }
            for (seq, payload) in rows {
                if u64::try_from(seq)? >= through {
                    break 'pages;
                }
                let event: Event = serde_json::from_value(payload)?;
                self.advance(u64::try_from(seq)?, &event, checkpoint);
                after = seq;
                if self.sealed && self.prompt_end {
                    break 'pages;
                }
            }
        }
        Ok(())
    }
}

/// A hot cursor is complete if the requested prefix is still retained. If
/// not, take the durable barrier before reading the missing interval.
fn hot_goal_pages(hub: &Hub, target: &str, after: u64, through: u64) -> Option<Vec<Vec<Envelope>>> {
    let mut before = through;
    let mut pages = Vec::new();
    loop {
        let (rows, next, reached_start) = hub.history_page(target, before)?;
        let covered = reached_start
            || rows
                .first()
                .is_some_and(|entry| entry.seq <= after.saturating_add(1));
        pages.push(rows);
        if covered {
            return Some(pages);
        }
        before = next.filter(|next| *next < before)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::runtime_wire::delegation_goal::GOAL_EVIDENCE_UPDATE;

    fn push(hub: &Hub, target: &str, update: Value) {
        hub.push(target, Event::Update { update });
    }

    fn goal_update(status: &str) -> Value {
        json!({"sessionUpdate":GOAL_EVIDENCE_UPDATE,"_meta":{"cowboyGoal":{"status":status}}})
    }

    fn goal_boundary(id: &str, phase: &str) -> Value {
        json!({"sessionUpdate":GOAL_EVIDENCE_UPDATE,"_meta":{"cowboyGoalTurn":{"turnId":id,"phase":phase,"stopReason":"end_turn"}}})
    }

    fn answer(text: &str) -> Value {
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}})
    }

    fn turn_end(hub: &Hub, target: &str) {
        hub.push(
            target,
            Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None,
            },
        );
        hub.set_status(target, Status::Running, None);
    }

    fn initial_goal(state: &AppState, target: &str, final_text: &str, enabled: bool) -> PeerWatch {
        let prompt = format!("initial:{target}");
        state.hub.set_setting(
            format!(
                "{}{target}",
                crate::core::settings_keys::DELEGATION_TASK_PREFIX
            ),
            json!({"planner":"planner","task_id":"build","goal_mode":enabled}),
        );
        state.hub.push_tagged(target, Event::Update {
            update: json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"brief"}}),
        }, Some(prompt.clone()));
        push(&state.hub, target, goal_update("active"));
        push(&state.hub, target, goal_boundary("first", "started"));
        push(&state.hub, target, answer(final_text));
        push(&state.hub, target, goal_boundary("first", "completed"));
        turn_end(&state.hub, target);
        Watch::new(
            "planner".into(),
            Some(crate::server::capability_exposure::test_support::OWNER_ID.into()),
            target.into(),
            prompt,
            true,
        )
        .record
    }

    #[tokio::test]
    async fn peer_watch_goal_holds_intermediate_turn_and_reads_final_native_reply() {
        let fixture = super::super::tests::fixture().await;
        fixture.add("planner", "codex", false).await;
        fixture.add("executor", "codex", false).await;
        let state = &fixture.state;
        let record = initial_goal(state, "executor", "Still implementing", true);
        let mut watch = GoalWatch::new(state, &record);
        assert_eq!(
            watch.resolve(state, &record).await.unwrap().progress,
            PromptProgress::Running
        );
        assert!(watch.pending());
        assert!(
            observe_executor(state, "executor", watch.pending())
                .idle
                .is_some(),
            "active goal's idle gap keeps the existing no-activity reminder clock"
        );

        let hub = &state.hub;
        push(hub, "executor", goal_boundary("second", "started"));
        push(
            hub,
            "executor",
            json!({"sessionUpdate":"tool_call","toolCallId":"check","status":"completed"}),
        );
        push(hub, "executor", answer("Everything passed.\nSTA"));
        assert_eq!(
            watch.resolve(state, &record).await.unwrap().progress,
            PromptProgress::Running
        );
        // Hub coalesces this onto the preceding answer's canonical seq. An
        // incremental watch cannot discard that unfinished message prefix.
        push(hub, "executor", answer("TUS: done\nEVIDENCE: tests passed"));
        push(hub, "executor", goal_update("active"));
        push(hub, "executor", goal_boundary("second", "completed"));
        let resolved = watch.resolve(state, &record).await.unwrap();
        assert!(matches!(resolved.progress, PromptProgress::Finished { .. }));
        let summary = resolved.summary.unwrap();
        assert_eq!(
            summary.final_text,
            "Everything passed.\nSTATUS: done\nEVIDENCE: tests passed"
        );
        assert_eq!(summary.tool_calls, 1);
        assert!(!watch.pending());

        // Later unrelated output must not replace an already terminal report.
        push(hub, "executor", goal_boundary("third", "started"));
        push(hub, "executor", answer("Other task"));
        push(hub, "executor", goal_boundary("third", "completed"));
        assert_eq!(
            watch
                .resolve(state, &record)
                .await
                .unwrap()
                .summary
                .unwrap(),
            summary
        );
    }

    #[tokio::test]
    async fn peer_watch_goal_accepts_all_terminal_reports_and_inactive_states() {
        let fixture = super::super::tests::fixture().await;
        fixture.add("planner", "codex", false).await;
        let state = &fixture.state;
        for code in ["done", "done_with_concerns", "blocked", "needs_context"] {
            fixture.add(code, "codex", false).await;
            let record = initial_goal(
                state,
                code,
                &format!("Report\nSTATUS: {code}\nEVIDENCE: abc"),
                true,
            );
            let completed = GoalWatch::new(state, &record)
                .resolve(state, &record)
                .await
                .unwrap();
            assert!(matches!(
                completed.progress,
                PromptProgress::Finished { .. }
            ));
            assert!(completed.summary.unwrap().final_text.contains(code));
        }
        for code in ["paused", "blocked", "limited", "complete", "cleared"] {
            let id = format!("state-{code}");
            fixture.add(&id, "codex", false).await;
            let record = initial_goal(state, &id, "STATUS: done | blocked", true);
            let mut watch = GoalWatch::new(state, &record);
            assert_eq!(
                watch.resolve(state, &record).await.unwrap().progress,
                PromptProgress::Running
            );
            push(&state.hub, &id, goal_update(code));
            let settled = watch.resolve(state, &record).await.unwrap();
            assert!(matches!(settled.progress, PromptProgress::Finished { .. }));
            assert_eq!(
                settled.summary.unwrap().final_text,
                "STATUS: done | blocked"
            );
        }
        fixture.add("opt-out", "codex", false).await;
        let record = initial_goal(state, "opt-out", "ordinary result", false);
        assert!(matches!(
            GoalWatch::new(state, &record)
                .resolve(state, &record)
                .await
                .unwrap()
                .progress,
            PromptProgress::Finished { .. }
        ));
    }

    #[tokio::test]
    async fn peer_watch_goal_waits_for_final_boundary_after_native_completion_status() {
        let fixture = super::super::tests::fixture().await;
        fixture.add("planner", "codex", false).await;
        fixture.add("executor", "codex", false).await;
        let state = &fixture.state;
        let record = initial_goal(state, "executor", "intermediate", true);
        let mut watch = GoalWatch::new(state, &record);
        assert_eq!(
            watch.resolve(state, &record).await.unwrap().progress,
            PromptProgress::Running
        );
        push(&state.hub, "executor", goal_boundary("second", "started"));
        push(&state.hub, "executor", answer("native terminal reply"));
        push(&state.hub, "executor", goal_update("complete"));
        assert_eq!(
            watch.resolve(state, &record).await.unwrap().progress,
            PromptProgress::Running,
            "status before a native turn boundary must not report the previous turn"
        );
        push(&state.hub, "executor", goal_boundary("second", "completed"));
        let resolved = watch.resolve(state, &record).await.unwrap();
        assert!(matches!(resolved.progress, PromptProgress::Finished { .. }));
        assert_eq!(
            resolved.summary.unwrap().final_text,
            "native terminal reply"
        );
    }

    #[test]
    fn peer_watch_counts_unanchored_active_subagents_and_deduplicates_anchors() {
        assert_eq!(
            count_children(
                ["passive", "durable", "stale"].into_iter(),
                [("durable", true), ("new", true), ("stale", false)].into_iter()
            ),
            3
        );
    }

    #[test]
    fn peer_watch_pending_work_line_omits_empty_and_names_each_kind() {
        assert_eq!(format_line([("call", 0)]), None);
        assert_eq!(
            format_line([("call", 1), ("command", 1)]).unwrap(),
            "Executor still has 1 call and 1 command pending; it may continue on its own. Send a notify:true follow-up if you need its final result."
        );
        assert!(
            format_line([("scheduled draft", 2)])
                .unwrap()
                .contains("2 scheduled drafts")
        );
    }
}
