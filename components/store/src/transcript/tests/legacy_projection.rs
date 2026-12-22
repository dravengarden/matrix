//! The Hub's projection as it was before `transcript::projection`, kept as a
//! test oracle. Only locks, metrics and logs are left out. Do not maintain it:
//! delete it together with the Hub's transcript.

use std::collections::{BTreeMap, HashMap, VecDeque};

use serde_json::Value;

use crate::agent_model::{Event, Status};
use crate::model::{Envelope, counts_as_activity};
use crate::persistence::EventReducer;
use crate::prompt_origin::{
    DeliveryOrigin, apply_authoritative_prompt_origin, is_linked_session_preamble,
    take_matching_projected_prompt_echo,
};
use crate::transcript::projection::SubagentEnding;
use crate::transcript_anchors::{
    SUBAGENT_UPDATE, SnapshotMark, SnapshotVerdict, judge_snapshot, mark_of, valid_id,
};

const HYDRATED_PENDING_ECHO_MAX_BLOCKS: usize = 16;

#[derive(Default)]
pub struct Session {
    pub next_seq: u64,
    pub log: Vec<Envelope>,
    pub reducer: EventReducer,
    pub active_turn_id: Option<String>,
    pub active_echo: Option<ActiveEcho>,
    pub pending_echoes: HashMap<String, (DeliveryOrigin, usize)>,
    pub pending_echo_order: VecDeque<String>,
    pub dispatched_origins: HashMap<String, DeliveryOrigin>,
    pub marks: BTreeMap<String, SnapshotMark>,
}

impl Session {
    /// `push_tagged_from_worker` and `push_tagged_inner`, up to the row.
    pub fn push(
        &mut self,
        mut event: Event,
        mut cmid: Option<String>,
        from_worker: bool,
        expected_turn_id: Option<&str>,
    ) -> Option<u64> {
        let s = self;
        if from_worker
            && let Event::Update { update } = &mut event
            && let Some(own) = update.get_mut("_cowboy").and_then(Value::as_object_mut)
        {
            own.remove("doc_card");
        }
        crate::persistence::compact_inbound_event(&mut event);
        let subagent_child = live_subagent_child(&event).map(str::to_owned);
        if let Some(tid) = expected_turn_id
            && s.active_turn_id
                .as_deref()
                .is_some_and(|active| active != tid)
        {
            return None;
        }
        if repeated_live_lifecycle(&s.log, &event) {
            return None;
        }
        let seq = s.next_seq;
        let mut subagent_ending = None;
        if let (Some(child), Event::Update { update }) = (&subagent_child, &event) {
            subagent_ending = Some(accept_subagent_snapshot(&mut s.marks, child, update, seq)?);
        }
        if !annotate_dispatched_prompt(s, &mut event, &mut cmid, from_worker) {
            return None;
        }
        if let Event::PermissionResolved { request_id, .. } = &event
            && permission_already_resolved(s.log.iter().map(|entry| &entry.event), request_id)
        {
            return None;
        }
        s.next_seq += 1;
        if subagent_child.is_some() {
            stamp_subagent_snapshot(&mut event, seq, subagent_ending);
        }
        let envelope = Envelope {
            session_id: "s".to_owned(),
            seq,
            event,
            cmid,
        };
        if let Some(canonical) = s.reducer.reduce(envelope) {
            match s
                .log
                .binary_search_by_key(&canonical.seq, |entry| entry.seq)
            {
                Ok(index) => s.log[index] = canonical,
                Err(_) if canonical.seq == seq => s.log.push(canonical),
                Err(_) => {}
            }
        }
        Some(seq)
    }
}

fn is_user_message_chunk(envelope: &Envelope) -> bool {
    matches!(&envelope.event, Event::Update { update }
        if update.get("sessionUpdate").and_then(Value::as_str) == Some("user_message_chunk"))
}

pub struct ActiveEcho {
    cmid: String,
    origin: DeliveryOrigin,
    remaining: usize,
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

fn annotate_dispatched_prompt(
    s: &mut Session,
    event: &mut Event,
    cmid: &mut Option<String>,
    from_worker: bool,
) -> bool {
    // Only a complete, verified echo can span out-of-band startup
    // metadata while waiting for a provider replay. Incomplete dispatch
    // echoes retain the strict contiguity rule.
    let preserves_replay = matches!(event, Event::Update { .. }) && !counts_as_activity(event);
    let Event::Update { update } = event else {
        s.active_echo = None;
        return true;
    };
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("user_message_chunk") {
        if !(preserves_replay
            && s.active_echo
                .as_ref()
                .is_some_and(ActiveEcho::awaits_linked_replay))
        {
            s.active_echo = None;
        }
        return true;
    }
    // Match by exact accepted content, never by a worker's origin label
    // or native messageId. A tagged replay still goes through the
    // one-shot authorization below and fails closed.
    if from_worker
        && cmid.is_none()
        && let Some(active) = s.active_echo.as_mut()
        && active.take_linked_replay(update)
    {
        if !active.awaits_linked_replay() {
            s.active_echo = None;
        }
        return false;
    }
    // Preserve runtime-injected `<system-reminder>` / review prompts.
    if update
        .pointer("/promptOrigin/actor")
        .and_then(Value::as_str)
        == Some("agent")
    {
        s.active_echo = None;
        if from_worker {
            *cmid = None;
        }
        return true;
    }
    if let Some(id) = cmid.as_deref() {
        if let Some((origin, expected_blocks)) = s.pending_echoes.remove(id) {
            s.pending_echo_order.retain(|seen| seen != id);
            apply_authoritative_prompt_origin(update, &origin);
            s.active_echo = Some(ActiveEcho::new(
                id,
                origin,
                expected_blocks,
                update,
                from_worker,
            ));
            return true;
        }
        if s.log.last().is_some_and(is_user_message_chunk)
            && let Some(active) = s.active_echo.as_mut()
            && active.remaining > 0
            && active.cmid == id
        {
            active.append(update);
            return true;
        }
        if !from_worker && let Some(origin) = s.dispatched_origins.get(id) {
            let origin = origin.clone();
            apply_authoritative_prompt_origin(update, &origin);
            s.active_echo = Some(ActiveEcho::new(
                id,
                origin,
                HYDRATED_PENDING_ECHO_MAX_BLOCKS + 1,
                update,
                false,
            ));
            return true;
        }
        s.active_echo = None;
        if from_worker {
            let unverified = DeliveryOrigin::cowboy("unverified_worker");
            apply_authoritative_prompt_origin(update, &unverified);
            *cmid = None;
        }
        return true;
    }
    // Continuation block (`cmid == None`) of a multi-block dispatched prompt.
    if s.log.last().is_some_and(is_user_message_chunk)
        && let Some(active) = s.active_echo.as_mut()
        && active.remaining > 0
    {
        active.append(update);
        return true;
    }
    s.active_echo = None;
    if from_worker {
        let unverified = DeliveryOrigin::cowboy("unverified_worker");
        apply_authoritative_prompt_origin(update, &unverified);
    }
    true
}

fn repeated_live_lifecycle(log: &[Envelope], event: &Event) -> bool {
    let Event::Lifecycle {
        status: status @ (Status::Starting | Status::Running | Status::Busy),
        detail,
    } = event
    else {
        return false;
    };
    log.iter().rev().find_map(|env| match &env.event {
        Event::Lifecycle {
            status: previous,
            detail: previous_detail,
        } => Some(previous == status && previous_detail == detail),
        Event::TurnEnd { .. } => Some(false),
        _ => None,
    }) == Some(true)
}

fn accept_subagent_snapshot(
    marks: &mut BTreeMap<String, SnapshotMark>,
    child: &str,
    update: &Value,
    seq: u64,
) -> Option<SubagentEnding> {
    let mut mark = mark_of(update);
    let previous = marks.get(child);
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
    match judge_snapshot(previous, &mark) {
        SnapshotVerdict::Duplicate => {
            return None;
        }
        SnapshotVerdict::Stale => {
            return None;
        }
        SnapshotVerdict::Conflict => {}
        SnapshotVerdict::Accept => {}
    }
    marks.insert(child.to_owned(), mark);
    Some(ending)
}

fn stamp_subagent_snapshot(event: &mut Event, seq: u64, ending: Option<SubagentEnding>) {
    let Event::Update { update } = event else {
        return;
    };
    let Some(object) = update.as_object_mut() else {
        return;
    };
    // I2: order snapshots by Controller receipt seq.
    object.insert("observedSeq".to_owned(), Value::from(seq));
    // One terminal occurrence keeps its seq through later metadata updates.
    let terminal = match ending {
        Some(SubagentEnding::Ended(terminal)) => Some(terminal),
        Some(SubagentEnding::AlreadyEnded(terminal)) => terminal,
        _ => None,
    };
    if let Some(terminal) = terminal {
        object.insert("terminalSeq".to_owned(), Value::from(terminal));
    } else {
        object.remove("terminalSeq");
    }
}

fn live_subagent_child(event: &Event) -> Option<&str> {
    match event {
        Event::Update { update }
            if update.get("sessionUpdate").and_then(Value::as_str) == Some(SUBAGENT_UPDATE) =>
        {
            update
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|child| valid_id(child))
        }
        _ => None,
    }
}

fn permission_already_resolved<'a>(
    log: impl DoubleEndedIterator<Item = &'a Event>,
    request_id: &str,
) -> bool {
    log.rev()
        .find_map(|event| match event {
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
