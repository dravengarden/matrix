//! The reducer as it was before `blocks`, kept verbatim as a test oracle.
//! Do not maintain it: delete it together with the legacy store writer.

use std::collections::HashMap;

use super::super::{
    compact_canonical_tool_output, compact_inbound_event, envelope_tool_is_terminal,
    is_pure_terminal_output_delta,
};
use crate::agent_model::Event;
use crate::model::Envelope;

#[derive(Clone)]
struct TextSlot {
    kind: String,
    message_id: Option<String>,
    envelope: Envelope,
}

#[derive(Default)]
#[allow(dead_code)]
pub struct EventReducer {
    text: HashMap<String, TextSlot>,
    tools: HashMap<(String, String), Envelope>,
    /// `(session, anchor key)` -> seq of that subagent's or Call's row. A
    /// bounded LRU: eviction forgets one entry, never the whole map, and the
    /// store writer resolves a miss through `transcript_anchors` before it
    /// treats a key as new (docs/background-tasks.md#durable-anchors).
    anchors: crate::transcript_anchors::AnchorIndex,
    /// Exclusive sequence floor per session below which canonical rows are
    /// frozen for child lineage branches. Updates after a freeze allocate a
    /// fresh `seq >= floor` instead of mutating frozen rows in place.
    freeze_floors: HashMap<String, u64>,
}

#[allow(dead_code)]
impl EventReducer {
    /// A reducer whose anchor index forgets beyond `capacity` keys (tests).
    #[must_use]
    pub fn with_anchor_capacity(capacity: usize) -> Self {
        Self {
            anchors: crate::transcript_anchors::AnchorIndex::with_capacity(capacity),
            ..Self::default()
        }
    }

    pub fn clear_session(&mut self, session_id: &str) {
        self.text.remove(session_id);
        self.tools.retain(|(session, _), _| session != session_id);
        self.anchors.remove_session(session_id);
        self.freeze_floors.remove(session_id);
        self.shrink_tools_if_sparse();
    }

    /// Freeze every canonical row `< before_seq` for `session_id` so later
    /// streaming chunks, tool updates, and subagent/Call anchor snapshots
    /// never overwrite an inherited prefix in place.
    pub fn set_freeze_floor(&mut self, session_id: &str, before_seq: u64) {
        if before_seq == 0 {
            return;
        }
        let floor = self
            .freeze_floors
            .entry(session_id.to_owned())
            .and_modify(|existing| *existing = (*existing).max(before_seq))
            .or_insert(before_seq);
        let floor = *floor;
        if self
            .text
            .get(session_id)
            .is_some_and(|slot| slot.envelope.seq < floor)
        {
            self.text.remove(session_id);
        }
    }

    #[must_use]
    pub fn freeze_floor(&self, session_id: &str) -> u64 {
        self.freeze_floors.get(session_id).copied().unwrap_or(0)
    }

    #[must_use]
    pub fn snapshot_freeze_floors(&self) -> Vec<(String, u64)> {
        self.freeze_floors
            .iter()
            .filter(|&(_, &floor)| floor > 0)
            .map(|(sid, &floor)| (sid.clone(), floor))
            .collect()
    }

    /// Whether this reducer already knows the anchor, without counting a hit.
    #[must_use]
    pub fn knows_anchor(&self, session_id: &str, key: &str) -> bool {
        self.anchors.contains(session_id, key)
    }

    /// Adopt a durable anchor resolved outside the reducer (the store, or the
    /// table rows warmed at start). Later snapshots replace that row.
    pub fn adopt_anchor(&mut self, session_id: &str, key: &str, seq: u64) {
        if seq < self.freeze_floor(session_id) {
            return;
        }
        self.anchors.insert(session_id, key, seq);
    }

    /// Forget a speculative or uncommitted anchor, so the next write of the key
    /// resolves through the durable table instead of trusting it.
    pub fn forget_anchor(&mut self, session_id: &str, key: &str) {
        self.anchors.remove(session_id, key);
    }

    /// The anchor seq this reducer resolves for a key, if it knows one.
    pub fn anchor_seq(&mut self, session_id: &str, key: &str) -> Option<u64> {
        self.anchors.get(session_id, key)
    }

    /// A subagent snapshot or Call anchor is complete, so its row is replaced
    /// in place. It survives turn ends (a subagent can outlive the prompt that
    /// launched it) and never interrupts the parent's streamed message.
    fn reduce_anchor(&mut self, mut env: Envelope, key: &str) -> Envelope {
        let floor = self.freeze_floor(&env.session_id);
        if let Some(seq) = self.anchors.get(&env.session_id, key)
            && seq >= floor
        {
            env.seq = seq;
            return env;
        }
        self.anchors.insert(&env.session_id, key, env.seq);
        env
    }

    /// Convert the high-frequency ACP event stream into stable history rows.
    /// Live WS clients receive compact deltas (duplicate `rawOutput` already
    /// stripped at ingest). Durable history and the Hub hot tail use this
    /// canonical form. A returned envelope may reuse an earlier seq, causing an
    /// UPSERT or in-memory replacement.
    pub fn reduce(&mut self, mut env: Envelope) -> Option<Envelope> {
        // Also normalize replayed/raw completions before merging them. Otherwise
        // the merge would discard a raw-only result before it can be projected.
        compact_inbound_event(&mut env.event);
        let sid = env.session_id.clone();
        let Event::Update { update } = &env.event else {
            self.text.remove(&sid);
            if matches!(env.event, Event::TurnEnd { .. } | Event::Lifecycle { .. }) {
                self.tools.retain(|(session, _), _| session != &sid);
                self.shrink_tools_if_sparse();
            }
            return Some(env);
        };
        let kind = update
            .get("sessionUpdate")
            .and_then(serde_json::Value::as_str);
        if matches!(kind, Some("usage_update" | "session_info_update")) {
            return None;
        }
        if let Some(key) = crate::transcript_anchors::anchor_key(update) {
            return Some(self.reduce_anchor(env, &key));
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
            return None;
        }
        // A compaction summary streams like a message; its compaction identity
        // takes the place of the message identity when coalescing.
        if matches!(
            kind,
            Some("agent_message_chunk" | "agent_thought_chunk" | "compaction_summary_chunk")
        ) {
            let text = update
                .get("content")
                .and_then(|content| content.get("text"))
                .and_then(serde_json::Value::as_str);
            let message_id = update
                .get(if kind == Some("compaction_summary_chunk") {
                    "compactionId"
                } else {
                    "messageId"
                })
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            if let (Some(kind), Some(chunk)) = (kind, text) {
                let floor = self.freeze_floor(&sid);
                if let Some(slot) = self.text.get_mut(&sid)
                    && slot.envelope.seq >= floor
                    && slot.kind == kind
                    && slot.message_id == message_id
                    && let Event::Update { update } = &mut slot.envelope.event
                    && let Some(value) = update
                        .get_mut("content")
                        .and_then(|content| content.get_mut("text"))
                {
                    let mut joined = value.as_str().unwrap_or_default().to_owned();
                    joined.push_str(chunk);
                    *value = serde_json::Value::String(joined);
                    return Some(slot.envelope.clone());
                }
                self.text.insert(
                    sid,
                    TextSlot {
                        kind: kind.to_owned(),
                        message_id,
                        envelope: env.clone(),
                    },
                );
                return Some(env);
            }
        }
        self.text.remove(&sid);
        if matches!(kind, Some("tool_call" | "tool_call_update")) {
            let tool_id = update
                .get("toolCallId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if !tool_id.is_empty() {
                let key = (sid, tool_id);
                if kind == Some("tool_call_update") {
                    if let Some(canonical) = self.reduce_tool_update(&key, &env) {
                        return Some(canonical);
                    }
                } else {
                    let mut canonical = env;
                    compact_canonical_tool_output(&mut canonical);
                    if !envelope_tool_is_terminal(&canonical) {
                        self.tools.insert(key, canonical.clone());
                    }
                    return Some(canonical);
                }
            }
            let mut canonical = env;
            compact_canonical_tool_output(&mut canonical);
            return Some(canonical);
        }
        Some(env)
    }

    /// A long autonomous turn can finish thousands of tools. Their payloads are
    /// removed at the terminal update above; release an unusually large hash
    /// table at the next lifecycle boundary as well instead of pinning its peak
    /// bucket allocation for the rest of the daemon lifetime.
    fn reduce_tool_update(&mut self, key: &(String, String), env: &Envelope) -> Option<Envelope> {
        let mut terminal = false;
        let mut canonical = None;
        let floor = self.freeze_floor(&key.0);
        if let Some(tool_env) = self.tools.get_mut(key) {
            if tool_env.seq < floor {
                // Keep the pre-fork tool row immutable; rebase the
                // accumulated tool snapshot onto the new post-freeze seq.
                tool_env.seq = env.seq;
            }
            let mut merged = false;
            if let (
                Event::Update {
                    update: base_update,
                },
                Event::Update { update: delta },
            ) = (&mut tool_env.event, &env.event)
                && let (Some(base_object), Some(delta)) =
                    (base_update.as_object_mut(), delta.as_object())
            {
                for (name, value) in delta {
                    if name != "sessionUpdate" && name != "rawOutput" {
                        base_object.insert(name.clone(), value.clone());
                    }
                }
                base_object.insert(
                    "sessionUpdate".to_owned(),
                    serde_json::Value::String("tool_call".to_owned()),
                );
                merged = true;
            }
            if merged {
                compact_canonical_tool_output(tool_env);
                terminal = envelope_tool_is_terminal(tool_env);
                canonical = Some(tool_env.clone());
            }
        }
        if terminal {
            self.tools.remove(key);
        }
        canonical
    }

    fn shrink_tools_if_sparse(&mut self) {
        const LARGE_TOOL_TABLE: usize = 256;
        if self.tools.capacity() > LARGE_TOOL_TABLE
            && self.tools.len().saturating_mul(4) < self.tools.capacity()
        {
            self.tools.shrink_to(LARGE_TOOL_TABLE);
        }
    }
}
