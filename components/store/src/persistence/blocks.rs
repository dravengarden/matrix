//! The transcript reducer as a pure state machine for one session.
//!
//! [`OpenBlocks`] holds only what later events can still change: the text
//! block being streamed, the tool calls without a terminal status and the
//! freeze floor of a fork. [`OpenBlocks::step`] takes one explicit [`Input`]
//! and returns one explicit [`Step`]; it does no I/O and reads no clock. The
//! state is serializable, and it can be rebuilt from the stored rows that are
//! still marked open ([`OpenBlocks::hydrate`]).
//!
//! The position of an anchored row (a subagent, a Call or a widget) is an
//! input, because its index belongs to the caller: a bounded process-wide LRU
//! for the Hub and the store writer, the session's own rows for the transcript
//! record.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    compact_canonical_tool_output, compact_inbound_event, envelope_tool_is_terminal,
    is_pure_terminal_output_delta,
};
use crate::agent_model::Event;
use crate::model::Envelope;

/// Why a stored row can still change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenKind {
    Text,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OpenText {
    kind: String,
    message_id: Option<String>,
    envelope: Envelope,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OpenBlocks {
    text: Option<OpenText>,
    /// By `toolCallId`.
    tools: BTreeMap<String, Envelope>,
    /// Rows below this sequence are inherited by a fork and never change.
    freeze_floor: u64,
}

/// Consumed at once, so boxing the event would only add an allocation to
/// every delta.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Input {
    Event {
        envelope: Envelope,
        /// The row this event's anchor key already owns, if it has one.
        anchor: Option<u64>,
    },
    /// Freeze every row below `before_seq` for a fork.
    Freeze { before_seq: u64 },
    /// The conversation was cleared. Every open row closes. The floor stays,
    /// because a fork can still read the rows below it.
    Clear,
}

/// The row one input wrote.
#[derive(Debug, Clone, Default)]
pub enum RowChange {
    /// The input is live only or rowless.
    #[default]
    None,
    /// The open text block changed; read it with [`OpenBlocks::open_text`].
    OpenText { seq: u64 },
    /// An open tool call changed; read it with [`OpenBlocks::open_tool`].
    OpenTool { seq: u64, id: String },
    /// A complete row that no later input extends. A later snapshot of the same
    /// anchor may still replace it.
    Settled(Box<Envelope>),
}

/// The key and row of an anchor that this input placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorPlaced {
    pub key: String,
    pub seq: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Step {
    /// Rows that stopped being open, with their final content. They precede
    /// `row`, and never share its sequence.
    pub closed: Vec<Envelope>,
    pub row: RowChange,
    pub placed: Option<AnchorPlaced>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HydrationError {
    /// The row's content does not belong to an open block of this kind.
    WrongContent { seq: u64, kind: OpenKind },
    /// Two rows claim the same open block.
    Duplicate { seq: u64, kind: OpenKind },
}

impl std::fmt::Display for HydrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongContent { seq, kind } => {
                write!(f, "row {seq} is not an open {kind:?} block")
            }
            Self::Duplicate { seq, kind } => {
                write!(f, "row {seq} repeats an open {kind:?} block")
            }
        }
    }
}

impl std::error::Error for HydrationError {}

/// The coalescing identity of a streamed text event: its kind and the message
/// (or compaction) it belongs to. `None` when the event is not streamed text.
fn text_identity(update: &serde_json::Value) -> Option<(&str, Option<&str>)> {
    let kind = update
        .get("sessionUpdate")
        .and_then(serde_json::Value::as_str)?;
    // A compaction summary streams like a message; its compaction identity
    // takes the place of the message identity when coalescing.
    let id = match kind {
        "agent_message_chunk" | "agent_thought_chunk" => "messageId",
        "compaction_summary_chunk" => "compactionId",
        _ => return None,
    };
    chunk_text(update)?;
    Some((kind, update.get(id).and_then(serde_json::Value::as_str)))
}

fn chunk_text(update: &serde_json::Value) -> Option<&str> {
    update.get("content")?.get("text")?.as_str()
}

fn tool_id(update: &serde_json::Value) -> Option<&str> {
    update
        .get("toolCallId")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())
}

impl OpenBlocks {
    /// Rebuild the state from the rows stored as open and the stored floor.
    pub fn hydrate(
        freeze_floor: u64,
        open: impl IntoIterator<Item = (OpenKind, Envelope)>,
    ) -> Result<Self, HydrationError> {
        let mut blocks = Self {
            freeze_floor,
            ..Self::default()
        };
        for (kind, envelope) in open {
            let seq = envelope.seq;
            let wrong = HydrationError::WrongContent { seq, kind };
            let Event::Update { update } = &envelope.event else {
                return Err(wrong);
            };
            let duplicate = match kind {
                OpenKind::Text => {
                    let (kind, message_id) = text_identity(update).ok_or(wrong)?;
                    let text = OpenText {
                        kind: kind.to_owned(),
                        message_id: message_id.map(str::to_owned),
                        envelope,
                    };
                    blocks.text.replace(text).is_some()
                }
                OpenKind::Tool => {
                    let id = tool_id(update).ok_or(wrong)?.to_owned();
                    blocks.tools.insert(id, envelope).is_some()
                }
            };
            if duplicate {
                return Err(HydrationError::Duplicate { seq, kind });
            }
        }
        Ok(blocks)
    }

    #[must_use]
    pub fn freeze_floor(&self) -> u64 {
        self.freeze_floor
    }

    /// Nothing here differs from a session never seen before.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_none() && self.tools.is_empty() && self.freeze_floor == 0
    }

    #[must_use]
    pub fn open_text(&self) -> Option<&Envelope> {
        self.text.as_ref().map(|text| &text.envelope)
    }

    #[must_use]
    pub fn open_tool(&self, id: &str) -> Option<&Envelope> {
        self.tools.get(id)
    }

    /// Every row a later input can still extend.
    pub fn open_rows(&self) -> impl Iterator<Item = (OpenKind, &Envelope)> {
        self.open_text()
            .map(|envelope| (OpenKind::Text, envelope))
            .into_iter()
            .chain(self.tools.values().map(|row| (OpenKind::Tool, row)))
    }

    /// The whole row a step wrote. This copies an open row, so callers that
    /// write at a checkpoint read [`Self::open_rows`] once instead.
    #[must_use]
    pub fn canonical(&self, row: RowChange) -> Option<Envelope> {
        match row {
            RowChange::None => None,
            RowChange::OpenText { .. } => self.open_text().cloned(),
            RowChange::OpenTool { id, .. } => self.open_tool(&id).cloned(),
            RowChange::Settled(envelope) => Some(*envelope),
        }
    }

    pub fn step(&mut self, input: Input) -> Step {
        match input {
            Input::Event { envelope, anchor } => self.event(envelope, anchor),
            Input::Freeze { before_seq } => self.freeze(before_seq),
            Input::Clear => {
                let mut step = Step::default();
                self.close_text(&mut step);
                step.closed
                    .extend(std::mem::take(&mut self.tools).into_values());
                step
            }
        }
    }

    fn freeze(&mut self, before_seq: u64) -> Step {
        let mut step = Step::default();
        self.freeze_floor = self.freeze_floor.max(before_seq);
        if self
            .text
            .as_ref()
            .is_some_and(|text| text.envelope.seq < self.freeze_floor)
        {
            self.close_text(&mut step);
        }
        step
    }

    fn close_text(&mut self, step: &mut Step) {
        step.closed
            .extend(self.text.take().map(|text| text.envelope));
    }

    fn event(&mut self, mut env: Envelope, anchor: Option<u64>) -> Step {
        let mut step = Step::default();
        // Also normalize replayed/raw completions before merging them. Otherwise
        // the merge would discard a raw-only result before it can be projected.
        compact_inbound_event(&mut env.event);
        let Event::Update { update } = &env.event else {
            self.close_text(&mut step);
            if matches!(env.event, Event::TurnEnd { .. } | Event::Lifecycle { .. }) {
                step.closed
                    .extend(std::mem::take(&mut self.tools).into_values());
            }
            step.row = RowChange::Settled(Box::new(env));
            return step;
        };
        let kind = update
            .get("sessionUpdate")
            .and_then(serde_json::Value::as_str);
        if matches!(kind, Some("usage_update" | "session_info_update")) {
            return step;
        }
        // A subagent snapshot or Call anchor is complete, so its row is replaced
        // in place. It survives turn ends (a subagent can outlive the prompt that
        // launched it) and never interrupts the parent's streamed message.
        if let Some(key) = crate::transcript_anchors::anchor_key(update) {
            match anchor.filter(|seq| *seq >= self.freeze_floor) {
                Some(seq) => env.seq = seq,
                None => step.placed = Some(AnchorPlaced { key, seq: env.seq }),
            }
            step.row = RowChange::Settled(Box::new(env));
            return step;
        }
        // Codex exposes terminal stdout/stderr as an extension-only delta. It
        // is useful to connected clients while a command is running, but it is
        // not a self-contained transcript row: without the original tool_call
        // it renders nothing. In particular, a background command can keep
        // emitting after TurnEnd has finalized and evicted its tool slot. If we
        // persist those orphan deltas one row at a time, an unbounded `tail -f`
        // eventually pushes every renderable row out of the bounded bootstrap
        // window. Keep the raw broadcast live, advance the durable sequence
        // watermark in the store writer, and omit pure terminal deltas from the
        // canonical transcript. A semantic tool update carrying status/content
        // alongside `_meta` still follows the normal merge path below.
        if kind == Some("tool_call_update") && is_pure_terminal_output_delta(update) {
            return step;
        }
        if let Some((kind, message_id)) = text_identity(update) {
            if let Some(seq) = self.append_text(kind, message_id, update) {
                step.row = RowChange::OpenText { seq };
                return step;
            }
            let (kind, message_id) = (kind.to_owned(), message_id.map(str::to_owned));
            self.close_text(&mut step);
            step.row = RowChange::OpenText { seq: env.seq };
            self.text = Some(OpenText {
                kind,
                message_id,
                envelope: env,
            });
            return step;
        }
        self.close_text(&mut step);
        if matches!(kind, Some("tool_call" | "tool_call_update")) {
            let update_only = kind == Some("tool_call_update");
            self.tool_event(env, update_only, &mut step);
        } else {
            step.row = RowChange::Settled(Box::new(env));
        }
        step
    }

    /// Extend the open text block in place, when the chunk continues it.
    fn append_text(
        &mut self,
        kind: &str,
        message_id: Option<&str>,
        update: &serde_json::Value,
    ) -> Option<u64> {
        let text = self.text.as_mut()?;
        if text.envelope.seq < self.freeze_floor
            || text.kind != kind
            || text.message_id.as_deref() != message_id
        {
            return None;
        }
        let Event::Update { update: open } = &mut text.envelope.event else {
            return None;
        };
        let serde_json::Value::String(joined) = open.get_mut("content")?.get_mut("text")? else {
            return None;
        };
        joined.push_str(chunk_text(update)?);
        Some(text.envelope.seq)
    }

    fn tool_event(&mut self, mut env: Envelope, update_only: bool, step: &mut Step) {
        let id = match &env.event {
            Event::Update { update } => tool_id(update).map(str::to_owned),
            _ => None,
        };
        let known = id.filter(|id| !update_only || self.tools.contains_key(id));
        let Some(id) = known else {
            // An update without its call, or a call without an identity.
            compact_canonical_tool_output(&mut env);
            step.row = RowChange::Settled(Box::new(env));
            return;
        };
        if update_only {
            self.merge_tool(id, &env, step);
            return;
        }
        compact_canonical_tool_output(&mut env);
        if envelope_tool_is_terminal(&env) {
            // A call reported complete at once leaves an earlier open call that
            // reused its identity alone.
            step.row = RowChange::Settled(Box::new(env));
            return;
        }
        let seq = env.seq;
        step.closed.extend(self.tools.insert(id.clone(), env));
        step.row = RowChange::OpenTool { seq, id };
    }

    /// Fold an update into its open call.
    fn merge_tool(&mut self, id: String, env: &Envelope, step: &mut Step) {
        let Some(open) = self.tools.get_mut(&id) else {
            return;
        };
        if open.seq < self.freeze_floor {
            // Keep the pre-fork tool row immutable; rebase the accumulated tool
            // snapshot onto the new post-freeze seq.
            step.closed.push(open.clone());
            open.seq = env.seq;
        }
        if let (Event::Update { update: base }, Event::Update { update: delta }) =
            (&mut open.event, &env.event)
            && let (Some(base), Some(delta)) = (base.as_object_mut(), delta.as_object())
        {
            for (name, value) in delta {
                if name != "sessionUpdate" && name != "rawOutput" {
                    base.insert(name.clone(), value.clone());
                }
            }
            base.insert(
                "sessionUpdate".to_owned(),
                serde_json::Value::String("tool_call".to_owned()),
            );
        }
        compact_canonical_tool_output(open);
        let seq = open.seq;
        if envelope_tool_is_terminal(open) {
            step.row = self
                .tools
                .remove(&id)
                .map_or(RowChange::None, |row| RowChange::Settled(Box::new(row)));
        } else {
            step.row = RowChange::OpenTool { seq, id };
        }
    }
}
