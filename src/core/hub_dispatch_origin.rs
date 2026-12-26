//! Controller-authoritative prompt/steer dispatch origin tracking on the Hub.
//!
//! Keeps an in-memory bounded cache of `PromptDispatchRecord` per session
//! (hydrated from `prompt_dispatches` on startup and updated before every
//! handoff), plus a single-use `pending_echoes` set with exact dispatched block
//! counts so untrusted or legacy workers can never replay historical Owner
//! cmids or append forged untagged Owner chunks.

use super::*;
use crate::prompt_origin::{
    DeliveryOrigin, PromptDispatchRecord, is_owner_chunk_with_dispatches,
    newest_owner_turn_with_dispatches,
};

/// Up to `max_runs` newest authoritative owner prompt runs in a session's
/// retained log (returned by [`Hub::recent_owner_prompts_in_retained_log`]).
#[derive(Clone, Debug)]
pub struct RetainedOwnerPrompts {
    /// Newest first: `(start_seq, chunks_in_order, cut_at_log_start)`.
    pub runs: Vec<(u64, Vec<Envelope>, bool)>,
    pub first_seq: Option<u64>,
    /// Nothing older exists: the retained log is the session's whole history.
    pub whole: bool,
}

const MAX_SESSION_DISPATCH_ORIGINS: usize = 512;
const MAX_PENDING_ECHOES: usize = 64;
/// Upper bound on continuation blocks for a single prompt that was already in
/// flight across a Controller restart (whose exact block count was not saved).
const HYDRATED_PENDING_ECHO_MAX_BLOCKS: usize = transcript_projection::UNKNOWN_ECHO_BLOCKS;
pub(super) const DISPATCH_CMID_PREFIX: &str = "cowboy-dispatch:";

pub(super) fn ensure_dispatch_cmid(cmid: Option<String>) -> String {
    match cmid {
        Some(value) if !value.is_empty() => value,
        _ => format!("{DISPATCH_CMID_PREFIX}{}", uuid::Uuid::new_v4().simple()),
    }
}

fn note_pending_echo(s: &mut Session, cmid: &str, origin: DeliveryOrigin, expected_blocks: usize) {
    let blocks = expected_blocks.max(1);
    if let Some((existing_origin, existing_blocks)) = s.pending_echoes.get_mut(cmid) {
        if *existing_origin != origin {
            return;
        }
        *existing_blocks = (*existing_blocks).max(blocks);
        return;
    }
    while s.pending_echo_order.len() >= MAX_PENDING_ECHOES {
        if let Some(oldest) = s.pending_echo_order.pop_front() {
            s.pending_echoes.remove(&oldest);
        }
    }
    s.pending_echo_order.push_back(cmid.to_owned());
    s.pending_echoes.insert(cmid.to_owned(), (origin, blocks));
}

pub(super) fn remove_pending_echo(s: &mut Session, cmid: &str) {
    if s.pending_echoes.remove(cmid).is_some() {
        s.pending_echo_order.retain(|id| id != cmid);
    }
}

fn note_dispatch_origin(
    s: &mut Session,
    session_id: &str,
    cmid: &str,
    origin: DeliveryOrigin,
    trigger: DeliveryOrigin,
    dispatched_at_ms: i64,
    expected_blocks: usize,
) {
    let next_seq = s
        .dispatched_origins
        .values()
        .map(|r| r.dispatch_seq)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    if let Some(existing) = s.dispatched_origins.get_mut(cmid) {
        if existing.origin != origin || existing.undelivered_retired {
            // Fail closed: never arm or mutate a conflicting or durably retired entry.
            return;
        }
        existing.dispatched_at_ms = existing.dispatched_at_ms.max(dispatched_at_ms);
        existing.dispatch_seq = existing.dispatch_seq.max(next_seq);
        let kept_origin = existing.origin.clone();
        note_pending_echo(s, cmid, kept_origin, expected_blocks);
        return;
    }
    note_pending_echo(s, cmid, origin.clone(), expected_blocks);
    while s.dispatched_origin_order.len() >= MAX_SESSION_DISPATCH_ORIGINS {
        if let Some(oldest) = s.dispatched_origin_order.pop_front() {
            s.dispatched_origins.remove(&oldest);
        }
    }
    s.dispatched_origin_order.push_back(cmid.to_owned());
    s.dispatched_origins.insert(
        cmid.to_owned(),
        PromptDispatchRecord {
            session_id: session_id.to_owned(),
            cmid: cmid.to_owned(),
            origin,
            trigger,
            dispatched_at_ms,
            undelivered_retired: false,
            dispatch_seq: next_seq,
        },
    );
}

pub(super) fn arm_restored_dispatches(s: &mut Session, rows: Vec<PromptDispatchRecord>) {
    let Some(max_order) = rows
        .iter()
        .map(|r| (r.dispatch_seq, r.dispatched_at_ms))
        .max()
    else {
        return;
    };
    let trimmed_floor = (!s.reached_start)
        .then_some(s.restored_last_event_at_ms)
        .flatten();
    // Select the latest dispatch using durable per-session order
    // (`dispatch_seq`, falling back to `dispatched_at_ms` for legacy
    // rows with `dispatch_seq == 0`) and apply retirement to that exact
    // record so a backward clock step can never suppress a fresh
    // dispatch and retiring the latest dispatch never resurrects an
    // older row.
    let candidate = if max_order.0 > 0 {
        rows.into_iter()
            .rev()
            .find(|r| (r.dispatch_seq, r.dispatched_at_ms) == max_order)
            .filter(|r| {
                !r.undelivered_retired
                    && !s
                        .log
                        .iter()
                        .any(|env| env.cmid.as_deref() == Some(r.cmid.as_str()))
                    && !s
                        .drafts
                        .iter()
                        .any(|m| m.cmid.as_deref() == Some(r.cmid.as_str()))
            })
    } else {
        rows.into_iter()
            .rev()
            .filter(|r| r.dispatched_at_ms == max_order.1)
            .find(|r| {
                !r.undelivered_retired
                    && !s
                        .log
                        .iter()
                        .any(|env| env.cmid.as_deref() == Some(r.cmid.as_str()))
                    && !s
                        .drafts
                        .iter()
                        .any(|m| m.cmid.as_deref() == Some(r.cmid.as_str()))
            })
    };
    if let Some(record) = candidate
        && (record.dispatch_seq > 0
            || trimmed_floor.is_none_or(|floor| record.dispatched_at_ms >= floor))
    {
        note_pending_echo(
            s,
            &record.cmid,
            record.origin,
            HYDRATED_PENDING_ECHO_MAX_BLOCKS,
        );
    }
}

impl Hub {
    /// Record an authoritative dispatch origin in the Hub's per-session cache
    /// and arm its single-use pending worker echo. Called only AFTER durable
    /// provenance validation succeeds.
    pub fn record_prompt_dispatch(
        &self,
        session_id: &str,
        cmid: String,
        origin: DeliveryOrigin,
        trigger: DeliveryOrigin,
        dispatched_at_ms: i64,
    ) {
        let mut sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get_mut(session_id) else {
            return;
        };
        note_dispatch_origin(s, session_id, &cmid, origin, trigger, dispatched_at_ms, 1);
    }

    /// Disarm a pending worker echo when a dispatch or steer fails before
    /// handoff so refused attempts never leave stale echo authorizations.
    pub fn disarm_pending_echo(&self, session_id: &str, cmid: &str) {
        let mut sessions = self.inner.sessions.lock();
        if let Some(s) = sessions.get_mut(session_id) {
            remove_pending_echo(s, cmid);
        }
    }

    /// Whether THIS exact `cmid` was already parked as a recovery draft or
    /// retired in durable `prompt_dispatches` (never compares wall-clock times).
    #[must_use]
    pub fn is_cmid_parked_or_fenced(&self, session_id: &str, cmid: &str) -> bool {
        let in_session = self.inner.sessions.lock().get(session_id).is_some_and(|s| {
            s.drafts.iter().any(|m| m.cmid.as_deref() == Some(cmid))
                || self.actor_parks(s, cmid)
                || s.committed_parked_cmids.iter().any(|c| c == cmid)
                || s.dispatched_origins
                    .get(cmid)
                    .is_some_and(|rec| rec.undelivered_retired)
        });
        if in_session {
            return true;
        }
        self.inner
            .notice_claims
            .lock()
            .parked_recovery_cmids
            .get(session_id)
            .is_some_and(|ids| ids.iter().any(|c| c == cmid))
    }

    /// Record exact generated context/renewal preamble texts prepended at dispatch
    /// so later parking strips them even if linked sources changed (Finding 11).
    pub fn record_generated_preambles(&self, session_id: &str, cmid: &str, preambles: Vec<String>) {
        if preambles.is_empty() {
            return;
        }
        let mut claims = self.inner.notice_claims.lock();
        let entry = claims
            .generated_preambles
            .entry(session_id.to_owned())
            .or_default();
        entry.retain(|(existing, _)| existing != cmid);
        while entry.len() >= 16 {
            entry.pop_front();
        }
        entry.push_back((cmid.to_owned(), preambles));
    }

    #[must_use]
    pub fn generated_preambles_for(&self, session_id: &str, cmid: &str) -> Vec<String> {
        self.inner
            .notice_claims
            .lock()
            .generated_preambles
            .get(session_id)
            .and_then(|entries| {
                entries
                    .iter()
                    .rev()
                    .find(|(existing, _)| existing == cmid)
                    .map(|(_, preambles)| preambles.clone())
            })
            .unwrap_or_default()
    }

    /// Whether `cmid` has already echoed into this session's transcript.
    #[must_use]
    pub fn is_cmid_already_echoed(&self, session_id: &str, cmid: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        sessions
            .get(session_id)
            .is_some_and(|s| Self::echoed(s, cmid))
    }

    pub(super) fn echoed(s: &Session, cmid: &str) -> bool {
        s.dispatched_cmids
            .iter()
            .any(|seen| seen.cmid == cmid && seen.echoed)
            || s.log.iter().any(|env| env.cmid.as_deref() == Some(cmid))
    }

    /// Non-consuming check mirroring [`Self::take_pending_echo_for_undelivered`]
    /// so durable salvage can validate eligibility BEFORE committing SQL without
    /// consuming the one-shot authorization on a failed transaction (R5-H1).
    #[must_use]
    pub fn has_pending_echo_for_undelivered(&self, session_id: &str, cmid: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get(session_id) else {
            return false;
        };
        let echoed = s
            .dispatched_cmids
            .iter()
            .any(|seen| seen.cmid == cmid && seen.echoed)
            || s.log.iter().any(|env| env.cmid.as_deref() == Some(cmid));
        let retired_exact = s
            .dispatched_origins
            .get(cmid)
            .is_some_and(|rec| rec.undelivered_retired)
            || s.committed_parked_cmids.iter().any(|c| c == cmid);
        let parked_in_lifetime = self
            .inner
            .notice_claims
            .lock()
            .parked_recovery_cmids
            .get(session_id)
            .is_some_and(|ids| ids.iter().any(|c| c == cmid));
        let parked_or_retired = retired_exact
            || parked_in_lifetime
            || s.drafts.iter().any(|m| m.cmid.as_deref() == Some(cmid));
        !echoed && !parked_or_retired && s.pending_echoes.contains_key(cmid)
    }

    /// Consume a single-use pending echo authorization when an unverified
    /// (e.g. post-restart) `UndeliveredPrompt` arrives for an un-echoed
    /// dispatch. Returns `None` if already echoed or not armed.
    pub fn take_pending_echo_for_undelivered(
        &self,
        session_id: &str,
        cmid: &str,
    ) -> Option<DeliveryOrigin> {
        let mut sessions = self.inner.sessions.lock();
        let s = sessions.get_mut(session_id)?;
        let echoed = s
            .dispatched_cmids
            .iter()
            .any(|seen| seen.cmid == cmid && seen.echoed)
            || s.log.iter().any(|env| env.cmid.as_deref() == Some(cmid));
        let retired_exact = s
            .dispatched_origins
            .get(cmid)
            .is_some_and(|rec| rec.undelivered_retired)
            || s.committed_parked_cmids.iter().any(|c| c == cmid);
        let parked_in_lifetime = self
            .inner
            .notice_claims
            .lock()
            .parked_recovery_cmids
            .get(session_id)
            .is_some_and(|ids| ids.iter().any(|c| c == cmid));
        let parked_or_retired = retired_exact
            || parked_in_lifetime
            || s.drafts.iter().any(|m| m.cmid.as_deref() == Some(cmid));
        if echoed || parked_or_retired {
            remove_pending_echo(s, cmid);
            return None;
        }
        let (origin, _) = s.pending_echoes.remove(cmid)?;
        s.pending_echo_order.retain(|id| id != cmid);
        Some(origin)
    }

    /// Record the exact number of content blocks (including any prepended
    /// session-context preamble) handed to a worker for `(session_id, cmid)` so
    /// continuation-chunk stamping is strictly bounded to that count.
    pub fn set_pending_echo_blocks(&self, session_id: &str, cmid: &str, blocks: usize) {
        let mut sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get_mut(session_id) else {
            return;
        };
        let blocks = blocks.max(1);
        if let Some((_, existing_blocks)) = s.pending_echoes.get_mut(cmid) {
            *existing_blocks = blocks;
        } else if let Some(record) = s.dispatched_origins.get(cmid) {
            let origin = record.origin.clone();
            note_pending_echo(s, cmid, origin, blocks);
        }
    }

    /// Seed the Hub's per-session dispatch caches from durable
    /// `prompt_dispatches` rows loaded during Controller startup.
    ///
    /// Historical dispatches are placed in `dispatched_origins` for history
    /// scans and Retry lookups, NOT in `pending_echoes` (so a compromised
    /// worker cannot replay historical Owner cmids). Only the single newest
    /// un-echoed hydrated record at the session's latest `dispatched_at_ms` is
    /// armed in `pending_echoes`, provided its timestamp neither predates a
    /// trimmed hot log nor predates a newer echoed user turn.
    pub fn hydrate_prompt_dispatches(&self, records: Vec<PromptDispatchRecord>) {
        let mut sessions = self.inner.sessions.lock();
        let mut per_session: HashMap<String, Vec<PromptDispatchRecord>> = HashMap::new();
        for record in records {
            if let Some(s) = sessions.get_mut(&record.session_id) {
                if !s.dispatched_origins.contains_key(&record.cmid) {
                    while s.dispatched_origin_order.len() >= MAX_SESSION_DISPATCH_ORIGINS {
                        if let Some(oldest) = s.dispatched_origin_order.pop_front() {
                            s.dispatched_origins.remove(&oldest);
                        }
                    }
                    s.dispatched_origin_order.push_back(record.cmid.clone());
                    s.dispatched_origins
                        .insert(record.cmid.clone(), record.clone());
                }
                per_session
                    .entry(record.session_id.clone())
                    .or_default()
                    .push(record);
            }
        }
        for (session_id, rows) in per_session {
            let Some(s) = sessions.get_mut(&session_id) else {
                continue;
            };
            if let Some(cold) = &mut s.cold_tail {
                cold.deferred_dispatches.extend(rows);
            } else {
                arm_restored_dispatches(s, rows);
            }
        }
    }

    /// Look up the Controller-recorded dispatch origin for `(session_id, cmid)`.
    #[must_use]
    pub fn prompt_dispatch_origin(&self, session_id: &str, cmid: &str) -> Option<DeliveryOrigin> {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .and_then(|s| s.dispatched_origins.get(cmid))
            .map(|record| record.origin.clone())
    }

    /// Look up the full recorded dispatch record for `(session_id, cmid)`.
    #[must_use]
    pub fn prompt_dispatch_record(
        &self,
        session_id: &str,
        cmid: &str,
    ) -> Option<PromptDispatchRecord> {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .and_then(|s| s.dispatched_origins.get(cmid))
            .cloned()
    }

    /// The `cmid` of the session's newest `user_message_chunk` in the retained
    /// log, used by Retry to look up durable dispatch provenance before retrying.
    #[must_use]
    pub fn last_user_prompt_cmid(&self, session_id: &str) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        last_user_prompt(&s.log, None).cmid
    }

    /// Like [`Self::newest_in_retained_log`], specialized for owner turns using
    /// Controller-recorded `prompt_dispatches` instead of cmid prefix guessing.
    #[must_use]
    pub fn newest_owner_turn_in_retained_log(&self, session_id: &str) -> Option<RetainedLogScan> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let in_log = newest_owner_turn_with_dispatches(&s.log, |c| {
            s.dispatched_origins.get(c).map(|r| &r.origin)
        });
        let first_seq = s.log.first().map(|e| e.seq);
        let cut = !s.reached_start && in_log.is_some() && in_log == first_seq;
        Some(RetainedLogScan {
            newest_match: if cut {
                s.owner_turn_seq.filter(|seq| Some(*seq) <= in_log)
            } else {
                in_log.max(s.owner_turn_seq)
            },
            first_seq,
            whole: s.reached_start,
        })
    }

    /// Up to `max_runs` newest contiguous authoritative owner prompt runs in
    /// the retained log (newest first), using Controller-recorded
    /// `prompt_dispatches`. Each entry is `(start_seq, chunks_in_order, cut_at_start)`.
    #[must_use]
    pub fn recent_owner_prompts_in_retained_log(
        &self,
        session_id: &str,
        max_runs: usize,
    ) -> Option<RetainedOwnerPrompts> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let mut runs = Vec::new();
        let mut idx = s.log.len();
        while idx > 0 && runs.len() < max_runs {
            idx -= 1;
            if !Self::is_owner_envelope_for_session(s, &s.log[idx]) {
                continue;
            }
            let end = idx + 1;
            let mut start = idx;
            while start > 0 && Self::is_owner_envelope_for_session(s, &s.log[start - 1]) {
                start -= 1;
            }
            let cut = !s.reached_start && start == 0;
            runs.push((s.log[start].seq, s.log[start..end].to_vec(), cut));
            idx = start;
        }
        Some(RetainedOwnerPrompts {
            runs,
            first_seq: s.log.first().map(|e| e.seq),
            whole: s.reached_start,
        })
    }

    /// Visible root assistant text emitted immediately before `owner_turn_seq`
    /// (back to the previous owner prompt or the start of retained history).
    /// Returns `(text, reached_boundary)` where `reached_boundary` is true when
    /// an earlier owner prompt or the start of the session's history was seen.
    #[must_use]
    pub fn assistant_text_before_owner_turn_in_retained_log(
        &self,
        session_id: &str,
        owner_turn_seq: u64,
    ) -> Option<(String, bool)> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let mut envs: Vec<&Envelope> = Vec::new();
        let mut reached_boundary = s.reached_start;
        for env in s.log.iter().rev() {
            if env.seq >= owner_turn_seq {
                continue;
            }
            if Self::is_owner_envelope_for_session(s, env) {
                reached_boundary = true;
                break;
            }
            let Event::Update { update } = &env.event else {
                continue;
            };
            if update
                .get("sessionUpdate")
                .and_then(serde_json::Value::as_str)
                != Some("agent_message_chunk")
                || update.pointer("/_cowboy/subagent").is_some()
            {
                continue;
            }
            envs.push(env);
        }
        envs.reverse();
        let mut out = String::new();
        for env in envs {
            let Event::Update { update } = &env.event else {
                continue;
            };
            let Some(content) = update.get("content") else {
                continue;
            };
            if let Some(text) = content.get("text").and_then(serde_json::Value::as_str) {
                out.push_str(text);
            } else if let Some(blocks) = content.as_array() {
                for block in blocks {
                    if let Some(text) = block.get("text").and_then(serde_json::Value::as_str) {
                        out.push_str(text);
                    }
                }
            }
        }
        Some((out, reached_boundary))
    }

    pub(super) fn is_owner_envelope_for_session(s: &Session, envelope: &Envelope) -> bool {
        is_owner_chunk_with_dispatches(envelope, |c| s.dispatched_origins.get(c).map(|r| &r.origin))
    }

    /// Account for an accepted prompt just before it enters the canonical
    /// transcript. Return whether it cleared the durable handoff head.
    pub(super) fn note_projected_prompt(s: &mut Session, envelope: &Envelope) -> bool {
        // A send begins one turn at its first chunk, however many blocks follow.
        if Self::is_owner_envelope_for_session(s, envelope)
            && !s
                .log
                .last()
                .is_some_and(|prev| Self::is_owner_envelope_for_session(s, prev))
        {
            s.owner_turn_seq = Some(envelope.seq);
        }
        if is_user_message_chunk(envelope)
            && let Some(cmid) = envelope.cmid.as_deref()
        {
            if let Some(dispatched) = s.dispatched_cmids.iter_mut().find(|seen| seen.cmid == cmid) {
                // The bounded hot transcript can evict this echo before a
                // disconnected sender retries. Keep delivery evidence for as
                // long as its dispatch record still prevents re-execution.
                dispatched.echoed = true;
            }
            if s.durable_handoff_head
                .as_ref()
                .is_some_and(|(_, row)| row.cmid.as_deref() == Some(cmid))
            {
                s.durable_handoff_head = None;
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
#[path = "hub_dispatch_origin_tests.rs"]
mod tests;
