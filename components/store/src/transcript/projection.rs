//! Which events become transcript rows, and what they say, as a pure rule.
//!
//! After a crash the worker sends again what was not acknowledged. It must
//! then get the same rows as the first time. So the rule reads no clock and no
//! shared state; everything it depends on is an argument:
//!
//! - the Hub answers from the rows it holds in memory ([`HeldRows`]);
//! - the transcript record keeps a small [`ProjectionState`] that it stores in
//!   the same commit as the rows and D, so a replay after D continues from
//!   exactly the state that the first attempt had.
//!
//! What a worker's *status* means for a session (a refusal hold, a clean
//! recycle, a lost sandbox) is decided before this rule: it is a queue and turn
//! rule. This rule takes the resulting lifecycle event.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent_model::{Event, Status, TurnUsage};
use crate::model::{Envelope, counts_as_activity};
use crate::prompt_origin::{
    DeliveryOrigin, apply_authoritative_prompt_origin, is_linked_session_preamble,
    take_matching_projected_prompt_echo,
};
use crate::transcript_anchors::{
    SUBAGENT_UPDATE, SnapshotMark, SnapshotVerdict, judge_snapshot, mark_of, valid_id,
};

/// Dispatched prompts whose echo is still expected.
const MAX_ARMED: usize = 64;
/// Answered permission requests that a second answer is compared with.
const MAX_ANSWERED: usize = 64;

/// An event on its way into the transcript.
#[derive(Debug, Clone)]
pub struct Incoming {
    pub event: Event,
    pub cmid: Option<String>,
    /// The worker reports it. A prompt that the Controller did not dispatch is
    /// then never shown as the owner's.
    pub from_worker: bool,
    /// The turn that a turn end names.
    pub turn: Option<String>,
}

/// What the rule needs to know about the rows before the event.
pub trait History {
    /// The newest lifecycle row, unless a turn ended after it.
    fn phase(&self) -> Option<(Status, Option<&str>)>;
    /// The newest row about this request is its answer.
    fn answered(&self, request_id: &str) -> bool;
    /// The last row is a user message.
    fn follows_prompt(&self) -> bool;
}

/// A session's rows in memory, oldest first. An unknown older part may be
/// missing.
pub struct HeldRows<'a>(pub &'a [Envelope]);

impl History for HeldRows<'_> {
    fn phase(&self) -> Option<(Status, Option<&str>)> {
        self.0
            .iter()
            .rev()
            .find_map(|row| match &row.event {
                Event::Lifecycle { status, detail } => Some(Some((*status, detail.as_deref()))),
                Event::TurnEnd { .. } => Some(None),
                _ => None,
            })
            .flatten()
    }

    fn answered(&self, request_id: &str) -> bool {
        self.0
            .iter()
            .rev()
            .find_map(|row| match &row.event {
                Event::PermissionResolved {
                    request_id: seen, ..
                } if seen == request_id => Some(true),
                Event::PermissionRequest {
                    request_id: seen, ..
                } if seen == request_id => Some(false),
                _ => None,
            })
            .unwrap_or(false)
    }

    fn follows_prompt(&self) -> bool {
        self.0.last().is_some_and(|row| is_user_chunk(&row.event))
    }
}

/// Facts beside the rows.
#[derive(Debug, Clone, Default)]
pub struct Context<'a> {
    /// The sequence this event gets.
    pub seq: u64,
    pub active_turn: Option<&'a str>,
    /// Who sent the prompt that the Controller itself echoes with this `cmid`.
    pub dispatched: Option<DeliveryOrigin>,
    /// The last accepted snapshot of the subagent that the event is about.
    pub snapshot: Option<&'a SnapshotMark>,
}

/// Where an accepted subagent snapshot leaves its terminal occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentEnding {
    Working {
        first_snapshot: bool,
        after_idle: bool,
    },
    /// A new terminal occurrence starts at this snapshot.
    Ended(u64),
    /// Metadata of an occurrence that already ended, with its identity.
    AlreadyEnded(Option<u64>),
}

/// An accepted subagent snapshot (docs/background-tasks.md, I4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub child: String,
    pub mark: SnapshotMark,
    pub ending: SubagentEnding,
    /// The same revision came before with other content.
    pub conflict: bool,
}

#[derive(Debug, Clone)]
pub struct Projected {
    pub event: Event,
    pub cmid: Option<String>,
    pub snapshot: Option<Snapshot>,
}

/// Why an event gets no row and no sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// The turn that ended is not the current one.
    OtherTurn,
    /// The same live phase is reported by optimistic revive, a worker's status
    /// event and its snapshot, but it is one transcript fact.
    RepeatedPhase,
    DuplicateSnapshot,
    StaleSnapshot,
    /// The provider's own copy of a prompt that the worker already echoed.
    PromptReplay,
    /// A permission answered on two devices at once resolves once.
    AlreadyAnswered,
}

/// Only an armed dispatch can start an echo. Keep the accepted context-carrier
/// blocks for one exact inbound replay, until the next conversation activity.
/// Older retained workers may still replay the provider's version of a linked
/// prompt because they cannot match the leading runtime-annotated digest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveEcho {
    cmid: String,
    origin: DeliveryOrigin,
    remaining: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    linked_replay: Option<Vec<Value>>,
}

impl ActiveEcho {
    fn new(
        cmid: &str,
        origin: DeliveryOrigin,
        blocks: usize,
        update: &Value,
        from_worker: bool,
    ) -> Self {
        let linked_replay = update
            .get("content")
            .filter(|block| from_worker && blocks > 1 && is_linked_session_preamble(block))
            .map(|block| vec![block.clone()]);
        Self {
            cmid: cmid.to_owned(),
            origin,
            remaining: blocks.saturating_sub(1),
            linked_replay,
        }
    }

    fn append(&mut self, update: &mut Value) {
        apply_authoritative_prompt_origin(update, &self.origin);
        self.remaining -= 1;
        if let Some(replay) = self.linked_replay.as_mut() {
            if let Some(block) = update.get("content") {
                replay.push(block.clone());
            } else {
                self.linked_replay = None;
            }
        }
    }

    fn awaits_linked_replay(&self) -> bool {
        self.remaining == 0
            && self
                .linked_replay
                .as_ref()
                .is_some_and(|blocks| !blocks.is_empty())
    }

    fn take_linked_replay(&mut self, update: &Value) -> bool {
        self.remaining == 0
            && self
                .linked_replay
                .as_mut()
                .is_some_and(|blocks| take_matching_projected_prompt_echo(update, blocks))
    }
}

/// Blocks accepted after a Controller echo whose exact count is not known.
pub const UNKNOWN_ECHO_BLOCKS: usize = 16;

fn kind(event: &Event) -> Option<&str> {
    match event {
        Event::Update { update } => update.get("sessionUpdate").and_then(Value::as_str),
        _ => None,
    }
}

fn is_user_chunk(event: &Event) -> bool {
    kind(event) == Some("user_message_chunk")
}

/// The subagent that a snapshot is about.
#[must_use]
pub fn subagent_child(event: &Event) -> Option<&str> {
    let Event::Update { update } = event else {
        return None;
    };
    (kind(event) == Some(SUBAGENT_UPDATE))
        .then(|| update.get("sessionId").and_then(Value::as_str))
        .flatten()
        .filter(|child| valid_id(child))
}

/// The row of a turn that ended after another one had started. It keeps the
/// facts, but ends nothing.
#[must_use]
pub fn historical_turn_end(turn_id: &str, stop_reason: &str, usage: Option<TurnUsage>) -> Event {
    let mut update = serde_json::json!({
        "sessionUpdate": "historical_turn_end",
        "turnId": turn_id,
        "stopReason": stop_reason,
    });
    if let Some(usage) = usage.and_then(|usage| serde_json::to_value(usage).ok()) {
        update["usage"] = usage;
    }
    Event::Update { update }
}

fn is_other_turn(active: Option<&str>, turn: Option<&str>) -> bool {
    turn.is_some_and(|turn| active.is_some_and(|active| active != turn))
}

/// Decide one event. `take_armed` gives up the dispatch that was armed for a
/// `cmid`, with its origin and number of blocks; it is asked at most once.
/// A dropped event changes nothing except the echo that it ends or completes.
pub fn project(
    history: &impl History,
    echo: &mut Option<ActiveEcho>,
    take_armed: impl FnOnce(&str) -> Option<(DeliveryOrigin, usize)>,
    context: Context<'_>,
    incoming: Incoming,
) -> Result<Projected, Dropped> {
    let Incoming {
        mut event,
        mut cmid,
        from_worker,
        turn,
    } = incoming;
    if from_worker {
        strip_controller_card(&mut event);
    }
    if is_other_turn(context.active_turn, turn.as_deref()) {
        return Err(Dropped::OtherTurn);
    }
    // Before the echo: a Busy snapshot between the tagged preamble and the next
    // content block is not a new turn boundary.
    if repeats_phase(history, &event) {
        return Err(Dropped::RepeatedPhase);
    }
    let snapshot = match (&event, subagent_child(&event)) {
        (Event::Update { update }, Some(child)) => {
            Some(judge(child, update, context.snapshot, context.seq)?)
        }
        _ => None,
    };
    if !annotate_prompt(
        history,
        echo,
        take_armed,
        context.dispatched,
        &mut event,
        &mut cmid,
        from_worker,
    ) {
        return Err(Dropped::PromptReplay);
    }
    // "Same" means the same request, not the same ID: the ID is the agent's
    // JSON-RPC request ID, which starts over with every agent process. Only an
    // answer newer than the ID's latest request answers it.
    if let Event::PermissionResolved { request_id, .. } = &event
        && history.answered(request_id)
    {
        return Err(Dropped::AlreadyAnswered);
    }
    if let (Some(snapshot), Event::Update { update }) = (&snapshot, &mut event) {
        stamp(update, context.seq, snapshot.ending);
    }
    Ok(Projected {
        event,
        cmid,
        snapshot,
    })
}

/// This namespace is a Controller projection of an owner-scoped committed pin,
/// never an ACP or provider observation.
fn strip_controller_card(event: &mut Event) {
    if let Event::Update { update } = event
        && let Some(own) = update.get_mut("_cowboy").and_then(Value::as_object_mut)
    {
        own.remove("doc_card");
    }
}

/// Repeated terminal statuses can carry new failure or cleanup evidence, and a
/// new turn after a turn end is a new Busy edge; both stay.
fn repeats_phase(history: &impl History, event: &Event) -> bool {
    let Event::Lifecycle {
        status: status @ (Status::Starting | Status::Running | Status::Busy),
        detail,
    } = event
    else {
        return false;
    };
    history.phase() == Some((*status, detail.as_deref()))
}

/// Whether a subagent snapshot is a new observation, and the identity of its
/// terminal occurrence.
fn judge(
    child: &str,
    update: &Value,
    previous: Option<&SnapshotMark>,
    seq: u64,
) -> Result<Snapshot, Dropped> {
    let mut mark = mark_of(update);
    let ending = match (mark.terminal, previous) {
        (false, previous) => {
            mark.terminal_seq = None;
            SubagentEnding::Working {
                first_snapshot: previous.is_none(),
                after_idle: previous.is_some_and(|previous| {
                    previous.terminal
                        && mark.incarnation.is_some()
                        && previous.incarnation == mark.incarnation
                }),
            }
        }
        (true, Some(previous)) if previous.terminal => {
            mark.terminal_seq = previous.terminal_seq;
            SubagentEnding::AlreadyEnded(previous.terminal_seq)
        }
        (true, _) => {
            mark.terminal_seq = Some(seq);
            SubagentEnding::Ended(seq)
        }
    };
    let conflict = match judge_snapshot(previous, &mark) {
        SnapshotVerdict::Duplicate => return Err(Dropped::DuplicateSnapshot),
        SnapshotVerdict::Stale => return Err(Dropped::StaleSnapshot),
        SnapshotVerdict::Conflict => true,
        SnapshotVerdict::Accept => false,
    };
    Ok(Snapshot {
        child: child.to_owned(),
        mark,
        ending,
        conflict,
    })
}

fn stamp(update: &mut Value, seq: u64, ending: SubagentEnding) {
    let Some(object) = update.as_object_mut() else {
        return;
    };
    // I2: order snapshots by Controller receipt seq.
    object.insert("observedSeq".to_owned(), Value::from(seq));
    // One terminal occurrence keeps its seq through later metadata updates.
    let terminal = match ending {
        SubagentEnding::Ended(terminal) => Some(terminal),
        SubagentEnding::AlreadyEnded(terminal) => terminal,
        SubagentEnding::Working { .. } => None,
    };
    if let Some(terminal) = terminal {
        object.insert("terminalSeq".to_owned(), Value::from(terminal));
    } else {
        object.remove("terminalSeq");
    }
}

/// Stamp `promptOrigin` on a `user_message_chunk` from what the Controller
/// dispatched, whatever the worker claims about it.
///
/// For live worker frames (`from_worker`):
/// - A chunk with a `cmid` is accepted only while that dispatch is armed. The
///   first echo uses it up, so a historical owner `cmid` can never be replayed.
/// - Later chunks are accepted only while contiguous with the active echo and
///   within the exact dispatched block count.
/// - Any replayed, unknown or excess chunk becomes `unverified_worker` and
///   loses its `cmid`, so no durable scan matches it to an owner dispatch.
///
/// Returns `false` only for the exact, untagged replay of a just-completed
/// context carrier. No new origin or echo budget is granted to that replay.
fn annotate_prompt(
    history: &impl History,
    echo: &mut Option<ActiveEcho>,
    take_armed: impl FnOnce(&str) -> Option<(DeliveryOrigin, usize)>,
    dispatched: Option<DeliveryOrigin>,
    event: &mut Event,
    cmid: &mut Option<String>,
    from_worker: bool,
) -> bool {
    // Only a complete, verified echo can span out-of-band startup metadata
    // while waiting for a provider replay. Incomplete dispatch echoes retain
    // the strict contiguity rule.
    let preserves_replay = matches!(event, Event::Update { .. }) && !counts_as_activity(event);
    let is_prompt = is_user_chunk(event);
    let Event::Update { update } = event else {
        *echo = None;
        return true;
    };
    if !is_prompt {
        if !(preserves_replay && echo.as_ref().is_some_and(ActiveEcho::awaits_linked_replay)) {
            *echo = None;
        }
        return true;
    }
    // Match by exact accepted content, never by a worker's origin label or
    // native messageId. A tagged replay still goes through the one-shot
    // authorization below and fails closed.
    if from_worker
        && cmid.is_none()
        && let Some(active) = echo.as_mut()
        && active.take_linked_replay(update)
    {
        if !active.awaits_linked_replay() {
            *echo = None;
        }
        return false;
    }
    // Preserve runtime-injected `<system-reminder>` / review prompts.
    if update
        .pointer("/promptOrigin/actor")
        .and_then(Value::as_str)
        == Some("agent")
    {
        *echo = None;
        if from_worker {
            *cmid = None;
        }
        return true;
    }
    let mut continues = |id: Option<&str>, update: &mut Value| {
        let active = echo.as_mut().filter(|active| {
            history.follows_prompt()
                && active.remaining > 0
                && id.is_none_or(|id| active.cmid == id)
        });
        active.map(|active| active.append(update)).is_some()
    };
    if let Some(id) = cmid.as_deref() {
        if let Some((origin, blocks)) = take_armed(id) {
            apply_authoritative_prompt_origin(update, &origin);
            *echo = Some(ActiveEcho::new(id, origin, blocks, update, from_worker));
            return true;
        }
        if continues(Some(id), update) {
            return true;
        }
        if !from_worker && let Some(origin) = dispatched {
            apply_authoritative_prompt_origin(update, &origin);
            let blocks = UNKNOWN_ECHO_BLOCKS + 1;
            *echo = Some(ActiveEcho::new(id, origin, blocks, update, false));
            return true;
        }
    } else if continues(None, update) {
        // A continuation block of a dispatched prompt with several blocks.
        return true;
    }
    *echo = None;
    if from_worker {
        apply_authoritative_prompt_origin(update, &DeliveryOrigin::cowboy("unverified_worker"));
        *cmid = None;
    }
    true
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Rows {
    phase: Option<(Status, Option<String>)>,
    /// Newest last.
    answered: VecDeque<String>,
    follows_prompt: bool,
}

impl History for Rows {
    fn phase(&self) -> Option<(Status, Option<&str>)> {
        let (status, detail) = self.phase.as_ref()?;
        Some((*status, detail.as_deref()))
    }

    fn answered(&self, request_id: &str) -> bool {
        self.answered.iter().any(|id| id == request_id)
    }

    fn follows_prompt(&self) -> bool {
        self.follows_prompt
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Armed {
    cmid: String,
    origin: DeliveryOrigin,
    blocks: usize,
}

/// Everything the rule remembers of one session, except the subagent marks:
/// those are read from the subagents' own rows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectionState {
    rows: Rows,
    active_turn: Option<String>,
    armed: VecDeque<Armed>,
    echo: Option<ActiveEcho>,
}

impl ProjectionState {
    /// Expect the echo of a prompt, before the prompt is sent. The first
    /// origin of a `cmid` stays.
    pub fn arm(&mut self, cmid: &str, origin: DeliveryOrigin, blocks: usize) {
        let blocks = blocks.max(1);
        if let Some(armed) = self.armed.iter_mut().find(|armed| armed.cmid == cmid) {
            if armed.origin == origin {
                armed.blocks = armed.blocks.max(blocks);
            }
            return;
        }
        while self.armed.len() >= MAX_ARMED {
            self.armed.pop_front();
        }
        self.armed.push_back(Armed {
            cmid: cmid.to_owned(),
            origin,
            blocks,
        });
    }

    /// The prompt was not sent, or came back.
    pub fn disarm(&mut self, cmid: &str) {
        self.armed.retain(|armed| armed.cmid != cmid);
    }

    pub fn turn_started(&mut self, turn_id: &str) {
        if self.active_turn.as_deref() != Some(turn_id) {
            // A repeated Busy phase can be coalesced in the transcript, but a
            // different turn never inherits an echo authorization.
            self.echo = None;
            self.active_turn = Some(turn_id.to_owned());
        }
    }

    /// The conversation was cleared. A running turn and prompts on their way
    /// go on.
    pub fn clear(&mut self) {
        self.rows = Rows::default();
        self.echo = None;
    }

    /// Decide one event. The end of another turn becomes its
    /// [`historical_turn_end`].
    pub fn project(
        &mut self,
        seq: u64,
        snapshot: Option<&SnapshotMark>,
        dispatched: Option<DeliveryOrigin>,
        mut incoming: Incoming,
    ) -> Result<Projected, Dropped> {
        if is_other_turn(self.active_turn.as_deref(), incoming.turn.as_deref())
            && let Event::TurnEnd { stop_reason, usage } = incoming.event
        {
            let turn = incoming.turn.take().unwrap_or_default();
            incoming.event = historical_turn_end(&turn, &stop_reason, usage);
        }
        let armed = &mut self.armed;
        project(
            &self.rows,
            &mut self.echo,
            |cmid| {
                let index = armed.iter().position(|armed| armed.cmid == cmid)?;
                armed
                    .remove(index)
                    .map(|armed| (armed.origin, armed.blocks))
            },
            Context {
                seq,
                active_turn: self.active_turn.as_deref(),
                dispatched,
                snapshot,
            },
            incoming,
        )
    }

    /// The projected event was applied; `new_row` says that it became the last
    /// row instead of changing an earlier one or none.
    pub fn applied(&mut self, event: &Event, new_row: bool) {
        if new_row {
            self.rows.follows_prompt = is_user_chunk(event);
        }
        match event {
            Event::Lifecycle { status, detail } => {
                let was = self.rows.phase.take().map(|(status, _)| status);
                let ended = matches!(
                    status,
                    Status::Exited | Status::Crashed | Status::Interrupted
                ) || (*status == Status::Running && was == Some(Status::Busy));
                if ended {
                    self.active_turn = None;
                }
                self.rows.phase = Some((*status, detail.clone()));
            }
            Event::TurnEnd { .. } => {
                self.rows.phase = None;
                self.active_turn = None;
            }
            Event::PermissionRequest { request_id, .. } => {
                self.rows.answered.retain(|id| id != request_id);
            }
            Event::PermissionResolved { request_id, .. } => {
                if self.rows.answered.len() >= MAX_ANSWERED {
                    self.rows.answered.pop_front();
                }
                self.rows.answered.push_back(request_id.clone());
            }
            Event::Update { .. } => {}
        }
    }
}
