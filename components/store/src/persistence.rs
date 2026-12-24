//! Canonicalization for the durable event stream.

use std::collections::HashMap;

use crate::agent_model::Event;
use crate::model::Envelope;

pub mod blocks;

use blocks::{Input, OpenBlocks};

/// Durable key carrying the originating client's message id beside the event.
/// `Event` is internally tagged and ignores unknown keys, so a Controller that
/// predates this field still reads every row.
pub(crate) const PERSISTED_CMID_KEY: &str = "cmid";
const PERSISTED_CMID_MAX_BYTES: usize = 128;

/// Serialize an envelope's event for durable storage, keeping the `cmid` of a
/// client-submitted prompt. A reconnecting client resends every unconfirmed
/// submit with the same id; only a persisted echo lets the restored Hub (and a
/// reloaded client reading its snapshot) recognise that the prompt already ran.
pub fn persisted_event_payload(envelope: &Envelope) -> serde_json::Result<serde_json::Value> {
    let mut payload = serde_json::to_value(&envelope.event)?;
    if let (Some(cmid), Some(object)) = (envelope.cmid.as_deref(), payload.as_object_mut())
        && !cmid.is_empty()
        && cmid.len() <= PERSISTED_CMID_MAX_BYTES
    {
        object.insert(
            PERSISTED_CMID_KEY.to_owned(),
            serde_json::Value::String(cmid.to_owned()),
        );
    }
    Ok(payload)
}

/// Remove and return the persisted `cmid`, leaving the plain event payload.
pub fn take_persisted_cmid(payload: &mut serde_json::Value) -> Option<String> {
    match payload.as_object_mut()?.remove(PERSISTED_CMID_KEY)? {
        serde_json::Value::String(cmid)
            if !cmid.is_empty() && cmid.len() <= PERSISTED_CMID_MAX_BYTES =>
        {
            Some(cmid)
        }
        _ => None,
    }
}

/// Joins the raw event stream of every session into stable history rows. The
/// rules live in [`blocks::OpenBlocks`]; this keeps one state per session and
/// the process-wide anchor index.
#[derive(Default)]
pub struct EventReducer {
    /// Sessions with an open block or a freeze floor. An idle session keeps no
    /// entry, so a long daemon lifetime does not pin past turns.
    sessions: HashMap<String, OpenBlocks>,
    /// `(session, anchor key)` -> seq of that subagent's or Call's row. A
    /// bounded LRU: eviction forgets one entry, never the whole map, and the
    /// store writer resolves a miss through `transcript_anchors` before it
    /// treats a key as new (docs/background-tasks.md#durable-anchors).
    anchors: crate::transcript_anchors::AnchorIndex,
}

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
        self.sessions.remove(session_id);
        self.anchors.remove_session(session_id);
    }

    /// Freeze every canonical row `< before_seq` for `session_id` so later
    /// streaming chunks, tool updates, and subagent/Call anchor snapshots
    /// never overwrite an inherited prefix in place.
    pub fn set_freeze_floor(&mut self, session_id: &str, before_seq: u64) {
        if before_seq == 0 {
            return;
        }
        self.sessions
            .entry(session_id.to_owned())
            .or_default()
            .step(Input::Freeze { before_seq });
    }

    #[must_use]
    pub fn freeze_floor(&self, session_id: &str) -> u64 {
        self.sessions
            .get(session_id)
            .map_or(0, OpenBlocks::freeze_floor)
    }

    #[must_use]
    pub fn snapshot_freeze_floors(&self) -> Vec<(String, u64)> {
        self.sessions
            .iter()
            .filter(|(_, blocks)| blocks.freeze_floor() > 0)
            .map(|(sid, blocks)| (sid.clone(), blocks.freeze_floor()))
            .collect()
    }

    /// The rows that later events of the session still change.
    #[must_use]
    pub fn open_rows(&self, session_id: &str) -> Vec<(u64, blocks::OpenKind)> {
        let blocks = self.sessions.get(session_id);
        blocks
            .into_iter()
            .flat_map(OpenBlocks::open_rows)
            .map(|(kind, row)| (row.seq, kind))
            .collect()
    }

    /// Go on with the open rows of a session that somebody else wrote.
    pub fn adopt_blocks(&mut self, session_id: &str, blocks: OpenBlocks) {
        if !blocks.is_empty() {
            self.sessions.insert(session_id.to_owned(), blocks);
        }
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

    /// Convert the high-frequency ACP event stream into stable history rows.
    /// Live WS clients receive compact deltas (duplicate `rawOutput` already
    /// stripped at ingest). Durable history and the Hub hot tail use this
    /// canonical form. A returned envelope may reuse an earlier seq, causing an
    /// UPSERT or in-memory replacement.
    pub fn reduce(&mut self, envelope: Envelope) -> Option<Envelope> {
        let key = match &envelope.event {
            Event::Update { update } => crate::transcript_anchors::anchor_key(update),
            _ => None,
        };
        let sid = envelope.session_id.clone();
        let anchor = key.and_then(|key| self.anchors.get(&sid, &key));
        let blocks = self.sessions.entry(sid.clone()).or_default();
        let step = blocks.step(Input::Event { envelope, anchor });
        let row = blocks.canonical(step.row);
        if blocks.is_empty() {
            self.sessions.remove(&sid);
        }
        if let Some(placed) = step.placed {
            self.anchors.insert(&sid, &placed.key, placed.seq);
        }
        row
    }
}

fn envelope_tool_is_terminal(envelope: &Envelope) -> bool {
    let Event::Update { update } = &envelope.event else {
        return false;
    };
    matches!(
        update.get("status").and_then(serde_json::Value::as_str),
        Some("completed" | "failed")
    )
}

/// Compact a raw ACP event before the Hub clones it into history, the
/// persistence queue, and live fan-out. Token chunks stay deltas; only the
/// duplicated multi-megabyte `rawOutput` object is removed.
pub fn compact_inbound_event(event: &mut Event) {
    match event {
        Event::Update { update } => compact_tool_update(update),
        Event::PermissionRequest { tool_call, .. } => compact_tool_update(tool_call),
        _ => {}
    }
}

/// Durable history and the Hub hot tail only need the fields the Cowboy client
/// can render. ACP adapters commonly duplicate multi-megabyte command/image
/// results in `rawOutput` even when `content` already carries the presentation.
/// A raw-only result is not a duplicate. Preserve it once in `content` for both
/// live subscribers and history. In particular Codex MCP reports the complete
/// `{result, error}` envelope only in `rawOutput`, without any ACP content.
pub fn compact_canonical_tool_output(envelope: &mut Envelope) {
    compact_inbound_event(&mut envelope.event);
}

pub fn compact_tool_update(update: &mut serde_json::Value) {
    crate::managed_calls::media::compact_metadata(update);
    let Some(update) = update.as_object_mut() else {
        return;
    };
    if !matches!(
        update
            .get("sessionUpdate")
            .and_then(serde_json::Value::as_str),
        Some("tool_call" | "tool_call_update")
    ) {
        return;
    }
    let Some(raw_output) = update.remove("rawOutput") else {
        return;
    };
    let has_content = update.get("content").is_some_and(|content| match content {
        serde_json::Value::Null => false,
        serde_json::Value::Array(blocks) => !blocks.is_empty(),
        _ => true,
    });
    if has_content {
        return;
    }
    let content = match raw_output {
        serde_json::Value::Object(mut raw)
            if raw
                .get("formatted_output")
                .is_some_and(serde_json::Value::is_string) =>
        {
            serde_json::json!([{
                "type": "raw_output", "text": raw.remove("formatted_output"),
            }])
        }
        raw => serde_json::json!([{ "type": "tool_result", "value": raw }]),
    };
    update.insert("content".to_owned(), content);
}

fn is_pure_terminal_output_delta(update: &serde_json::Value) -> bool {
    let Some(object) = update.as_object() else {
        return false;
    };
    object
        .keys()
        .all(|key| matches!(key.as_str(), "sessionUpdate" | "toolCallId" | "_meta"))
        && update
            .pointer("/_meta/terminal_output_delta/data")
            .is_some_and(serde_json::Value::is_string)
        && update
            .get("_meta")
            .and_then(serde_json::Value::as_object)
            .is_some_and(|meta| meta.keys().all(|key| key == "terminal_output_delta"))
}

/// Enforce the canonical in-memory hot-tail budget after restoring persisted
/// events. Storage applies an approximate serialized-byte bound before rows
/// cross the process boundary; this exact model-side pass accounts for decoded
/// strings and keeps the newest event when it alone exceeds the budget.
pub fn bound_restored_hot_log(log: &mut Vec<crate::model::Envelope>) -> bool {
    // Older rows may predate canonical raw-output compaction. Normalize them
    // before computing the in-process budget so a duplicated image/command
    // result does not become the one oversized event retained after restart.
    for envelope in log.iter_mut() {
        compact_canonical_tool_output(envelope);
    }
    let mut log_bytes = log.iter().fold(0usize, |size, envelope| {
        size.saturating_add(crate::model::estimated_envelope_bytes(envelope))
    });
    crate::model::trim_hot_log(log, &mut log_bytes, false, crate::model::HOT_TAIL_MAX_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(seq: u64, kind: &str, tool_id: &str) -> Envelope {
        Envelope {
            session_id: "session".to_owned(),
            seq,
            event: Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": kind,
                    "toolCallId": tool_id,
                    "title": format!("event-{seq}"),
                }),
            },
            cmid: None,
        }
    }

    #[test]
    fn persisted_payload_keeps_a_client_cmid_and_reads_legacy_rows() {
        let mut envelope = update(1, "user_message_chunk", "");
        envelope.cmid = Some("c-1".to_owned());
        let mut payload = persisted_event_payload(&envelope).expect("serialize");
        assert_eq!(payload["cmid"], "c-1");
        assert_eq!(take_persisted_cmid(&mut payload).as_deref(), Some("c-1"));
        assert!(payload.get("cmid").is_none());
        let event: Event = serde_json::from_value(payload).expect("plain event");
        assert!(matches!(event, Event::Update { .. }));

        for cmid in [None, Some(String::new()), Some("x".repeat(129))] {
            envelope.cmid = cmid;
            let payload = persisted_event_payload(&envelope).expect("serialize");
            assert!(
                payload.get("cmid").is_none(),
                "only a bounded client id is persisted"
            );
        }
        let mut legacy = serde_json::to_value(&envelope.event).expect("legacy row");
        assert!(take_persisted_cmid(&mut legacy).is_none());
        assert!(take_persisted_cmid(&mut serde_json::Value::Null).is_none());
    }

    #[test]
    fn compaction_summary_chunks_coalesce_per_compaction() {
        let summary = |seq, id: &str, text: &str| Envelope {
            session_id: "session".to_owned(),
            seq,
            event: Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "compaction_summary_chunk",
                    "compactionId": id,
                    "content": { "type": "text", "text": text },
                }),
            },
            cmid: None,
        };
        let text = |envelope: &Envelope| match &envelope.event {
            Event::Update { update } => update
                .pointer("/content/text")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            _ => None,
        };
        let mut reducer = EventReducer::default();
        let first = reducer.reduce(summary(1, "c-1", "Kept ")).expect("first");
        assert_eq!(first.seq, 1);
        let joined = reducer
            .reduce(summary(2, "c-1", "context."))
            .expect("joined");
        assert_eq!(joined.seq, 1);
        assert_eq!(text(&joined).as_deref(), Some("Kept context."));
        let next = reducer.reduce(summary(3, "c-2", "Later.")).expect("next");
        assert_eq!(next.seq, 3);
        assert_eq!(text(&next).as_deref(), Some("Later."));
    }

    #[test]
    fn a_subagent_keeps_one_row_across_turns_without_splitting_parent_text() {
        let event = |seq, update: serde_json::Value| Envelope {
            session_id: "session".to_owned(),
            seq,
            event: Event::Update { update },
            cmid: None,
        };
        let subagent = |seq, child: &str, revision: u64| {
            event(
                seq,
                serde_json::json!({
                    "sessionUpdate": crate::runtime_wire::SUBAGENT_UPDATE,
                    "sessionId": child,
                    "revision": revision,
                }),
            )
        };
        let text = |seq, text: &str| {
            event(
                seq,
                serde_json::json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": text },
                }),
            )
        };
        let mut reducer = EventReducer::default();
        assert_eq!(reducer.reduce(text(1, "Delegating ")).unwrap().seq, 1);
        assert_eq!(reducer.reduce(subagent(2, "child", 10)).unwrap().seq, 2);
        let joined = reducer.reduce(text(3, "now.")).unwrap();
        assert_eq!(joined.seq, 1, "a subagent row is out of band");
        let turn_end = Envelope {
            session_id: "session".to_owned(),
            seq: 4,
            event: Event::TurnEnd {
                usage: None,
                stop_reason: "end_turn".to_owned(),
            },
            cmid: None,
        };
        assert!(reducer.reduce(turn_end).is_some());
        let later = reducer.reduce(subagent(5, "child", 11)).unwrap();
        assert_eq!(later.seq, 2, "the latest snapshot replaces the first row");
        let Event::Update { update } = &later.event else {
            panic!("update");
        };
        assert_eq!(update["revision"], 11);
        assert_eq!(reducer.reduce(subagent(6, "other", 12)).unwrap().seq, 6);
        reducer.clear_session("session");
        assert_eq!(reducer.reduce(subagent(7, "child", 13)).unwrap().seq, 7);
    }

    #[test]
    fn clear_session_drops_reducer_state_from_the_old_transcript() {
        let mut reducer = EventReducer::default();
        assert!(reducer.reduce(update(1, "tool_call", "tool")).is_some());
        reducer.clear_session("session");

        let fresh = reducer
            .reduce(update(2, "tool_call_update", "tool"))
            .expect("fresh update");
        assert_eq!(fresh.seq, 2);
    }

    #[test]
    fn pure_terminal_output_is_live_only_even_after_turn_end() {
        let mut reducer = EventReducer::default();
        assert!(reducer.reduce(update(1, "tool_call", "tool")).is_some());
        assert!(
            reducer
                .reduce(Envelope {
                    session_id: "session".to_owned(),
                    seq: 2,
                    event: Event::TurnEnd {
                        usage: None,
                        stop_reason: "end_turn".to_owned(),
                    },
                    cmid: None,
                })
                .is_some()
        );
        let delta = Envelope {
            session_id: "session".to_owned(),
            seq: 3,
            event: Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tool",
                    "_meta": {
                        "terminal_output_delta": {
                            "terminal_id": "tool",
                            "data": "one more log line\n"
                        }
                    }
                }),
            },
            cmid: None,
        };
        assert!(reducer.reduce(delta).is_none());
    }

    #[test]
    fn semantic_tool_update_with_terminal_metadata_still_persists() {
        let mut reducer = EventReducer::default();
        assert!(reducer.reduce(update(1, "tool_call", "tool")).is_some());
        let completed = Envelope {
            session_id: "session".to_owned(),
            seq: 2,
            event: Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tool",
                    "status": "completed",
                    "_meta": {
                        "terminal_output_delta": {
                            "terminal_id": "tool",
                            "data": "done\n"
                        }
                    }
                }),
            },
            cmid: None,
        };
        let canonical = reducer.reduce(completed).expect("canonical completion");
        assert!(
            reducer.sessions.is_empty(),
            "completed payload must not stay live"
        );
        let Event::Update { update } = canonical.event else {
            panic!("expected update");
        };
        assert_eq!(update["status"], "completed");
    }

    #[test]
    fn canonical_tool_output_drops_duplicate_raw_output() {
        let mut reducer = EventReducer::default();
        let canonical = reducer
            .reduce(Envelope {
                session_id: "session".to_owned(),
                seq: 1,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "tool_call",
                        "toolCallId": "image",
                        "status": "completed",
                        "content": [{"type": "content", "content": {"type": "text", "text": "saved"}}],
                        "rawOutput": {"result": "x".repeat(2 * 1024 * 1024)},
                    }),
                },
                cmid: None,
            })
            .expect("canonical tool");
        let Event::Update { update } = canonical.event else {
            panic!("expected update");
        };
        assert!(update.get("rawOutput").is_none());
        assert_eq!(
            update
                .pointer("/content/0/content/text")
                .and_then(serde_json::Value::as_str),
            Some("saved")
        );
    }

    #[test]
    fn canonical_tool_output_preserves_formatted_output_fallback() {
        let mut reducer = EventReducer::default();
        let canonical = reducer
            .reduce(Envelope {
                session_id: "session".to_owned(),
                seq: 1,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "tool_call",
                        "toolCallId": "read",
                        "status": "completed",
                        "rawOutput": {"exit_code": 0, "formatted_output": "file bytes"},
                    }),
                },
                cmid: None,
            })
            .expect("canonical tool");
        let Event::Update { update } = canonical.event else {
            panic!("expected update");
        };
        assert!(update.get("rawOutput").is_none());
        assert_eq!(
            update
                .pointer("/content/0/text")
                .and_then(serde_json::Value::as_str),
            Some("file bytes")
        );
    }

    #[test]
    fn mcp_results_survive_ingest_reduction_and_replay_once() {
        // The pinned Codex ACP reports MCP completions only as rawOutput.
        // Other adapters use plain text, arrays, structured values or errors.
        for raw in [
            serde_json::json!({"result":{"content":[{"type":"text","text":"help calls"}],
                "structuredContent":{"api":"cowboy-ts-v1"}},"error":null}),
            serde_json::json!({"result":null,"error":{"message":"unavailable","code":42}}),
            serde_json::json!({"content":[],"structuredContent":{"hits":[]}}),
            serde_json::json!("plain result"),
            serde_json::json!([]),
            serde_json::json!(false),
            serde_json::json!(0),
            serde_json::Value::Null,
        ] {
            for already_compacted in [false, true] {
                let mut reducer = EventReducer::default();
                reducer.reduce(update(1, "tool_call", "mcp"));
                let mut completion = update(2, "tool_call_update", "mcp");
                let Event::Update { update } = &mut completion.event else {
                    unreachable!();
                };
                update["status"] = serde_json::json!("completed");
                update["content"] = serde_json::json!([]);
                update["rawOutput"] = raw.clone();
                if already_compacted {
                    compact_inbound_event(&mut completion.event);
                }
                let canonical = reducer.reduce(completion).expect("completion");
                assert_eq!(canonical.seq, 1, "keep one canonical tool row");
                let Event::Update { update } = &canonical.event else {
                    unreachable!();
                };
                assert!(update.get("rawOutput").is_none());
                assert_eq!(update["content"][0]["value"], raw);
                assert!(reducer.sessions.is_empty());
                let encoded = serde_json::to_vec(&canonical).expect("serialize");
                let replay: Envelope = serde_json::from_slice(&encoded).expect("replay");
                let replay = EventReducer::default()
                    .reduce(replay)
                    .expect("reduce replay");
                assert_eq!(serde_json::to_vec(&replay).unwrap(), encoded);
            }
        }
    }

    #[test]
    fn mcp_image_results_remain_available_for_artifact_externalization() {
        let mut event = Event::Update {
            update: serde_json::json!({"sessionUpdate":"tool_call_update","toolCallId":"image",
                "rawOutput":{"result":{"content":[{"type":"image","mimeType":"image/png",
                    "data":"image-bytes"}]},"error":null}}),
        };
        compact_inbound_event(&mut event);
        let Event::Update { update } = event else {
            unreachable!()
        };
        assert_eq!(
            update["content"][0]["value"]["result"]["content"][0]["data"],
            "image-bytes"
        );
    }

    #[test]
    fn freeze_floor_prevents_in_place_mutation_of_frozen_prefix() {
        let mut reducer = EventReducer::default();
        // 1. Streaming message chunk at seq 1.
        let c1 = reducer
            .reduce(Envelope {
                session_id: "s".to_owned(),
                seq: 1,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "agent_message_chunk",
                        "messageId": "m1",
                        "content": {"type": "text", "text": "hello "},
                    }),
                },
                cmid: None,
            })
            .unwrap();
        assert_eq!(c1.seq, 1);
        // 2. Running tool at seq 2.
        let t1 = reducer
            .reduce(Envelope {
                session_id: "s".to_owned(),
                seq: 2,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tool-1",
                        "title": "Run test",
                        "status": "in_progress",
                    }),
                },
                cmid: None,
            })
            .unwrap();
        assert_eq!(t1.seq, 2);
        // 3. Anchor at seq 3.
        let a1 = reducer
            .reduce(Envelope {
                session_id: "s".to_owned(),
                seq: 3,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "cowboy_subagent",
                        "subagentId": "sub-1",
                        "status": "running",
                    }),
                },
                cmid: None,
            })
            .unwrap();
        assert_eq!(a1.seq, 3);

        // Freeze prefix `< 4`.
        reducer.set_freeze_floor("s", 4);

        // Post-freeze text chunk allocates fresh seq 4 instead of mutating seq 1.
        let c2 = reducer
            .reduce(Envelope {
                session_id: "s".to_owned(),
                seq: 4,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "agent_message_chunk",
                        "messageId": "m1",
                        "content": {"type": "text", "text": "world"},
                    }),
                },
                cmid: None,
            })
            .unwrap();
        assert_eq!(c2.seq, 4);

        // Post-freeze tool update rebases onto seq 5 instead of mutating seq 2.
        let t2 = reducer
            .reduce(Envelope {
                session_id: "s".to_owned(),
                seq: 5,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tool-1",
                        "status": "completed",
                    }),
                },
                cmid: None,
            })
            .unwrap();
        assert_eq!(t2.seq, 5);
        let Event::Update { update } = &t2.event else {
            panic!("expected update");
        };
        assert_eq!(
            update["title"], "Run test",
            "rebased tool keeps original title"
        );
        assert_eq!(update["status"], "completed");

        // Post-freeze anchor allocates fresh seq 6 instead of mutating seq 3.
        let a2 = reducer
            .reduce(Envelope {
                session_id: "s".to_owned(),
                seq: 6,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "cowboy_subagent",
                        "subagentId": "sub-1",
                        "status": "completed",
                    }),
                },
                cmid: None,
            })
            .unwrap();
        assert_eq!(a2.seq, 6);

        // Adopting a frozen anchor seq is ignored.
        reducer.forget_anchor("s", "subagent:sub-1");
        reducer.adopt_anchor("s", "subagent:sub-1", 3);
        assert!(!reducer.knows_anchor("s", "subagent:sub-1"));
    }
}

#[cfg(test)]
pub(crate) mod blocks_tests;
