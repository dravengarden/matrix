//! Hard Controller guardrail restricting Codex Astra efforts above `high`
//! (`xhigh`, `max`, `ultra`, `persistent` or any unknown effort on a
//! `gpt-*-astra` model, e.g. `astra-6-3-max`) to explicit human requests,
//! human chat approval or Matrix UI approval (`Allow once`).
//!
//! Without such approval `models/routing.json` routes Codex reviews to
//! GPT-6.3-Astra Medium by default or High only for the critical class. Astra at low,
//! medium or high is not gated here. The error code keeps its historical
//! name `astra_max_approval_required` for client compatibility.

use std::time::Duration;

use serde_json::{Value, json};

use super::super::super::{AppState, background_tasks::CallOrigin};
use super::super::approval::{
    CONFLICT_CODE, DeferredCall, Gate, check_preset_durable, conflict, gate_preset,
};
use super::error;
use super::fable_gate::{
    contains_ascii_word, extract_prompt_text, has_conditional_rule_prefix, has_local_negation,
    has_postfix_negation, split_clauses, strip_injected_wrappers,
};
use super::review_routing::CallAdmissionCtx;
use crate::core::{Envelope, Hub};
use crate::managed_calls::Request;
use crate::store::Store;

const PAGE: usize = 200;
const MAX_DURABLE_PAGES: usize = 10;
const SCAN_DEADLINE: Duration = Duration::from_secs(2);
const TURN_END_HEADROOM: u64 = 128;

pub const ERROR_CODE: &str = "astra_max_approval_required";

/// Result of classifying a human prompt's intent toward Astra Max.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AstraMaxIntent {
    /// Human explicitly requested or named Astra Max without negating it.
    Requested,
    /// Human explicitly asked not to use / avoid / gate Astra Max.
    Negated,
    /// Human did not mention Astra Max.
    None,
}

/// Whether `choice` (a signed preset ID in `runnable` or a `custom:` option
/// map) selects an Astra effort above `high`, e.g. `gpt-6.3-astra` at
/// `xhigh`, `max`, `ultra` or `persistent`. Astra low/medium/high and every
/// other family return `false`.
pub fn is_restricted_preset(runnable: &Value, choice: &str) -> bool {
    crate::server::codex_models::values_of(runnable, choice)
        .is_some_and(|values| crate::server::codex_models::restricted_values(&values))
}

/// Enforce the restricted-effort guardrail on a review or design review preset
/// (fresh or continuation). Unrestricted presets pass immediately with zero reads.
#[allow(clippy::too_many_arguments)]
pub(super) async fn admit_review_astra_max(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    owner_turn: i64,
    request: &Request,
    runnable: &Value,
    provider: &str,
    same_vendor: bool,
    preset_id: &str,
    is_continue: bool,
    ctx: &CallAdmissionCtx<'_>,
) -> Result<(), Value> {
    if !is_restricted_preset(runnable, preset_id) {
        return Ok(());
    }
    if let Some(outcome) =
        check_existing_authorization(state, meta, owner_turn, request, (ctx.requested, preset_id))
            .await
    {
        return outcome;
    }
    let risk = request
        .labels
        .get(crate::managed_calls::review::RISK)
        .map_or("undeclared", String::as_str);
    let request_ui_approval = ctx.ask || matches!(ctx.origin, CallOrigin::Gateway);
    if request_ui_approval {
        let outcome = await_preset_approval(state, meta, request, provider, preset_id, ctx).await;
        let log_outcome = log_outcome(&outcome);
        super::super::selection::emit_routed(
            meta,
            Some(&ctx.call_id),
            request,
            provider,
            Some(preset_id),
            log_outcome,
        );
        tracing::info!(
            event_name = signal_codes::SignalCode::CowboyReviewRouted.as_str(),
            request_id = %request.request_id,
            purpose = ?request.purpose,
            provider,
            same_vendor,
            risk,
            explicit_preset = if is_continue { "" } else { preset_id },
            preset = preset_id,
            outcome = log_outcome,
            "review routed"
        );
        return outcome;
    }
    super::super::selection::emit_routed(
        meta,
        None,
        request,
        provider,
        Some(preset_id),
        ERROR_CODE,
    );
    tracing::info!(
        event_name = signal_codes::SignalCode::CowboyReviewRouted.as_str(),
        request_id = %request.request_id,
        purpose = ?request.purpose,
        provider,
        same_vendor,
        risk,
        explicit_preset = if is_continue { "" } else { preset_id },
        preset = preset_id,
        outcome = ERROR_CODE,
        "review routed"
    );
    let mut refused = error(ERROR_CODE, "not_submitted");
    refused["error"]["hint"] = json!(crate::server::codex_models::RESTRICTED_HINT);
    Err(refused)
}

/// Enforce the restricted-effort guardrail when an `analysis` call explicitly
/// names a restricted Astra preset or option map.
#[allow(clippy::too_many_arguments)]
pub(super) async fn admit_analysis_astra_max(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    owner_turn: i64,
    request: &Request,
    runnable: &Value,
    provider: &str,
    preset_id: &str,
    ctx: &CallAdmissionCtx<'_>,
) -> Result<(), Value> {
    if !is_restricted_preset(runnable, preset_id) {
        return Ok(());
    }
    if let Some(outcome) =
        check_existing_authorization(state, meta, owner_turn, request, (ctx.requested, preset_id))
            .await
    {
        return outcome;
    }
    let context_ask = !request.context.sessions.is_empty();
    let request_ui_approval = ctx.ask || matches!(ctx.origin, CallOrigin::Gateway);
    if request_ui_approval {
        let outcome = await_preset_approval(state, meta, request, provider, preset_id, ctx).await;
        let log_outcome = log_outcome(&outcome);
        tracing::info!(
            event_name = signal_codes::SignalCode::CowboyAnalysisRouted.as_str(),
            request_id = %request.request_id,
            provider,
            context_ask,
            preset = preset_id,
            outcome = log_outcome,
            "analysis routed"
        );
        return outcome;
    }
    tracing::info!(
        event_name = signal_codes::SignalCode::CowboyAnalysisRouted.as_str(),
        request_id = %request.request_id,
        provider,
        context_ask,
        preset = preset_id,
        outcome = ERROR_CODE,
        "analysis routed"
    );
    let mut refused = error(ERROR_CODE, "not_submitted");
    refused["error"]["hint"] = json!(crate::server::codex_models::RESTRICTED_HINT);
    Err(refused)
}

fn log_outcome(outcome: &Result<(), Value>) -> &'static str {
    match outcome {
        Ok(()) => "approved",
        Err(val) if val.get("approval").and_then(Value::as_str) == Some("pending") => {
            "astra_max_approval_pending"
        }
        Err(val) if val.pointer("/error/code").and_then(Value::as_str) == Some(CONFLICT_CODE) => {
            CONFLICT_CODE
        }
        Err(_) => "calls_declined",
    }
}

async fn check_existing_authorization(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    owner_turn: i64,
    request: &Request,
    (requested, preset_id): (&str, &str),
) -> Option<Result<(), Value>> {
    match check_preset_durable(state, &meta.id, request, requested, preset_id).await {
        // An unreadable approval ledger grants nothing; the owner's own
        // request below may still authorize the call.
        Err(refusal) => tracing::warn!(?refusal, "restricted preset approval unreadable"),
        Ok(Some(Gate::Pending) | None) => {}
        Ok(Some(Gate::Approved)) => return Some(Ok(())),
        Ok(Some(Gate::Declined)) => return Some(Err(error("calls_declined", "not_submitted"))),
        Ok(Some(Gate::Conflict)) => return Some(Err(conflict(None))),
    }
    if owner_requested_or_approved_astra_max(&state.hub, state.store.as_ref(), &meta.id, owner_turn)
        .await
    {
        return Some(Ok(()));
    }
    None
}

async fn await_preset_approval(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    request: &Request,
    provider: &str,
    preset_id: &str,
    ctx: &CallAdmissionCtx<'_>,
) -> Result<(), Value> {
    let deferred = matches!(ctx.origin, CallOrigin::Mcp { .. }).then(|| DeferredCall {
        approval_id: String::new(),
        requested: ctx.requested.to_owned(),
        request: request.clone(),
        preset: Some(preset_id.to_owned()),
        origin: ctx.origin.clone(),
    });
    let approvals = &state.managed_calls.approvals;
    let agents = (provider, ctx.requested);
    match gate_preset(state, &meta.id, request, agents, preset_id, deferred).await? {
        (Gate::Approved, _) => Ok(()),
        (Gate::Declined, _) => Err(error("calls_declined", "not_submitted")),
        (Gate::Conflict, approval_id) => Err(conflict(approval_id.as_deref())),
        (Gate::Pending, approval_id) => {
            state
                .hub
                .record_occurrence(crate::task_notifications::Occurrence::approval(
                    &meta.id,
                    &request.request_id,
                ));
            state
                .hub
                .broadcast_call_approval(&meta.id, approvals.view(&meta.id, &meta.provider));
            let mut refusal = error(ERROR_CODE, "not_submitted");
            refusal["approval"] = json!("pending");
            if let Some(id) = approval_id {
                refusal["approval_request_id"] = json!(id);
            }
            refusal["error"]["hint"] = json!(if matches!(ctx.origin, CallOrigin::Mcp { .. }) {
                "Waiting for the owner to approve this Codex Astra effort above high in Matrix. \
                 End your turn cleanly — if the owner clicks Allow once, Matrix will start the call automatically and deliver a completion notice; \
                 if declined, Matrix will notify you so you can fall back to automatic routing (omit preset)."
            } else {
                "Waiting for the owner to approve this Codex Astra effort above high in Matrix."
            });
            Err(refusal)
        }
    }
}

/// Whether the owner of `session_id` requested or approved a restricted Astra
/// effort in the current owner turn (see
/// [`owner_requested_or_approved_astra_max`]). Agent-created sessions and
/// delegations use this; they have no Matrix UI approval flow.
pub async fn owner_approved_restricted_effort(state: &AppState, session_id: &str) -> bool {
    let Some(store) = state.store.as_ref() else {
        return false;
    };
    let Ok(turn) = super::turn_budget::current_turn(&state.hub, store, session_id).await else {
        return false;
    };
    owner_requested_or_approved_astra_max(&state.hub, Some(store), session_id, turn).await
}

/// Check whether the parent session's authoritative human owner either:
/// 1. Explicitly requested Astra Max in the current `owner_turn` prompt or the
///    immediately preceding human prompt (without negating it in the current
///    prompt), OR
/// 2. Sent a short affirmative approval reply (`approve`, `批准`, `同意`, `可以`,
///    `ok`, `yes`, etc.) immediately after a visible root assistant turn that
///    explicitly asked for permission to use Astra Max.
pub async fn owner_requested_or_approved_astra_max(
    hub: &Hub,
    store: Option<&Store>,
    session_id: &str,
    owner_turn: i64,
) -> bool {
    let Ok(target_turn) = u64::try_from(owner_turn) else {
        return false;
    };
    if target_turn == 0 {
        return false;
    }
    let Some(retained) = hub.recent_owner_prompts_in_retained_log(session_id, 2) else {
        return false;
    };

    let mut resolved_current_none: Option<(u64, bool)> = None;
    if let Some((start_seq, chunks, cut)) = retained.runs.first()
        && !cut
        && *start_seq <= target_turn
    {
        let current_text = extract_prompt_text(chunks);
        match classify_astra_max_intent(&current_text) {
            AstraMaxIntent::Requested => return true,
            AstraMaxIntent::Negated => return false,
            AstraMaxIntent::None => {
                let short_approval = is_short_approval_reply(&current_text);
                if short_approval
                    && let Some((assistant_text, boundary)) =
                        hub.assistant_text_before_owner_turn_in_retained_log(session_id, *start_seq)
                {
                    if assistant_asked_for_astra_max_approval(&assistant_text) {
                        return true;
                    }
                    if boundary
                        && let Some((_, prev_chunks, prev_cut)) = retained.runs.get(1)
                        && !prev_cut
                    {
                        return classify_astra_max_intent(&extract_prompt_text(prev_chunks))
                            == AstraMaxIntent::Requested;
                    }
                    if boundary && retained.whole {
                        return false;
                    }
                } else if !short_approval {
                    if let Some((_, prev_chunks, prev_cut)) = retained.runs.get(1)
                        && !prev_cut
                    {
                        return classify_astra_max_intent(&extract_prompt_text(prev_chunks))
                            == AstraMaxIntent::Requested;
                    }
                    if retained.whole {
                        return false;
                    }
                }
                resolved_current_none = Some((*start_seq, short_approval));
            }
        }
    } else if retained.whole {
        return false;
    }

    let Some(store) = store else {
        return false;
    };
    durable_astra_max_authorized(store, session_id, target_turn, resolved_current_none).await
}

async fn durable_astra_max_authorized(
    store: &Store,
    session_id: &str,
    target_turn: u64,
    resolved_current_none: Option<(u64, bool)>,
) -> bool {
    let deadline = tokio::time::Instant::now() + SCAN_DEADLINE;
    let mut before = match resolved_current_none {
        Some((cur_start, _)) => cur_start,
        None => target_turn.saturating_add(TURN_END_HEADROOM),
    };
    let mut need_current = resolved_current_none.is_none();
    let mut check_assistant_for_approval = resolved_current_none.is_some_and(|(_, short)| short);
    let mut assistant_chunks_rev: Vec<Envelope> = Vec::new();
    let mut carry_tail: Vec<Envelope> = Vec::new();
    let mut pages_scanned = 0usize;

    while pages_scanned < MAX_DURABLE_PAGES && before > 0 {
        pages_scanned += 1;
        let Ok(Ok((mut page, next, done))) =
            tokio::time::timeout_at(deadline, store.history_page(session_id, before, PAGE)).await
        else {
            return false;
        };
        if !carry_tail.is_empty() {
            page.append(&mut carry_tail);
        }
        let cmids: Vec<String> = page.iter().filter_map(|e| e.cmid.clone()).collect();
        let Ok(Ok(dispatches)) = tokio::time::timeout_at(
            deadline,
            store.prompt_dispatches_by_cmids(session_id, &cmids),
        )
        .await
        else {
            return false;
        };

        let is_owner = |env: &Envelope| {
            crate::prompt_origin::is_owner_chunk_with_dispatches(env, |c| dispatches.get(c))
        };

        let mut idx = page.len();
        while idx > 0 {
            idx -= 1;
            if !is_owner(&page[idx]) {
                if !need_current && check_assistant_for_approval && is_root_agent_chunk(&page[idx])
                {
                    assistant_chunks_rev.push(page[idx].clone());
                }
                continue;
            }
            let end = idx + 1;
            let mut start = idx;
            while start > 0 && is_owner(&page[start - 1]) {
                start -= 1;
            }
            if start == 0 && !done {
                carry_tail = page[start..end].to_vec();
                break;
            }
            let run_start_seq = page[start].seq;
            if run_start_seq <= target_turn {
                let text = extract_prompt_text(&page[start..end]);
                let intent = classify_astra_max_intent(&text);
                if need_current {
                    match intent {
                        AstraMaxIntent::Requested => return true,
                        AstraMaxIntent::Negated => return false,
                        AstraMaxIntent::None => {
                            need_current = false;
                            check_assistant_for_approval = is_short_approval_reply(&text);
                        }
                    }
                } else {
                    if check_assistant_for_approval
                        && assistant_chunks_ask_for_astra_max(&mut assistant_chunks_rev)
                    {
                        return true;
                    }
                    return intent == AstraMaxIntent::Requested;
                }
            }
            idx = start;
        }

        if done {
            return !need_current
                && check_assistant_for_approval
                && assistant_chunks_ask_for_astra_max(&mut assistant_chunks_rev);
        }
        let Some(next_before) = next.filter(|n| *n < before) else {
            return false;
        };
        before = next_before;
    }
    false
}

fn is_root_agent_chunk(env: &Envelope) -> bool {
    let crate::agent_model::Event::Update { update } = &env.event else {
        return false;
    };
    update.get("sessionUpdate").and_then(Value::as_str) == Some("agent_message_chunk")
        && update.pointer("/_cowboy/subagent").is_none()
}

fn assistant_chunks_ask_for_astra_max(chunks_rev: &mut [Envelope]) -> bool {
    if chunks_rev.is_empty() {
        return false;
    }
    chunks_rev.reverse();
    let mut text = String::new();
    for env in chunks_rev.iter() {
        let crate::agent_model::Event::Update { update } = &env.event else {
            continue;
        };
        let Some(content) = update.get("content") else {
            continue;
        };
        if let Some(piece) = content.get("text").and_then(Value::as_str) {
            text.push_str(piece);
        } else if let Some(blocks) = content.as_array() {
            for block in blocks {
                if let Some(piece) = block.get("text").and_then(Value::as_str) {
                    text.push_str(piece);
                }
            }
        }
    }
    assistant_asked_for_astra_max_approval(&text)
}

/// Classify whether pure human prompt text explicitly requests Astra Max,
/// negates/restricts Astra Max, or does not mention Astra Max.
pub fn classify_astra_max_intent(text: &str) -> AstraMaxIntent {
    let cleaned = strip_injected_wrappers(text);
    let mut last_intent = AstraMaxIntent::None;
    for sentence in split_sentences(&cleaned) {
        // A question that mentions a restricted effort ("what does Astra 6.3
        // Ultra cost?") is not consent; only its negation still counts.
        let question = is_question(sentence);
        for clause in split_clauses(sentence) {
            for (start, end) in find_astra_max_mentions(clause) {
                let prefix = &clause[..start];
                let suffix = &clause[end..];
                if has_local_negation(prefix)
                    || has_conditional_rule_prefix(prefix)
                    || has_postfix_negation(suffix)
                {
                    last_intent = AstraMaxIntent::Negated;
                } else if !question {
                    last_intent = AstraMaxIntent::Requested;
                }
            }
        }
    }
    last_intent
}

fn is_question(sentence: &str) -> bool {
    let lower = sentence.to_ascii_lowercase();
    sentence.contains(['?', '？'])
        || ["多少", "价格", "价钱", "贵不贵", "什么区别"]
            .iter()
            .any(|cue| sentence.contains(cue))
        || ["how much", "what does", "what is", "cost", "price"]
            .iter()
            .any(|cue| contains_ascii_word(&lower, cue))
}

/// Find standalone mentions of a restricted Astra effort (`astra max`,
/// `astra-max`, `astra_max`, `astramax`, `astra amx`, `astra · max`,
/// `astra 6.3 xhigh`, `astra-6-3-ultra`, `gpt-6.3-astra:persistent`,
/// `6.3 max`, etc.) in `clause`, case-insensitively. Ignores `astra medium`,
/// `astra high` and other open efforts.
fn find_astra_max_mentions(clause: &str) -> Vec<(usize, usize)> {
    let bytes = clause.as_bytes();
    let mut hits = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(astra_end) =
            match_astra_token(bytes, i).or_else(|| match_version_token(clause, i))
        else {
            i += 1;
            continue;
        };
        if let Some(max_end) = match_following_max(clause, astra_end) {
            hits.push((i, max_end));
            i = max_end;
        } else {
            i = astra_end;
        }
    }
    hits
}

fn match_astra_token(bytes: &[u8], start: usize) -> Option<usize> {
    const TOKEN: &[u8] = b"astra";
    let end = start + TOKEN.len();
    if end > bytes.len() || !bytes[start..end].eq_ignore_ascii_case(TOKEN) {
        return None;
    }
    // Left boundary: allow standalone `astra` or model slug suffix `-astra` (e.g. `gpt-6.2-astra`).
    let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphabetic();
    if !left_ok {
        return None;
    }
    // Right boundary: either non-alphabetic separator or direct `max` (`astramax`).
    let right_ok = end == bytes.len()
        || !bytes[end].is_ascii_alphabetic()
        || bytes[end..].len() >= 3 && bytes[end..end + 3].eq_ignore_ascii_case(b"max");
    right_ok.then_some(end)
}

/// A standalone GPT 6.3 version token (`6.3`, `6-3`) that is not part of a
/// longer number, so `6.3 max` names a restricted 6.3 effort.
fn match_version_token(clause: &str, start: usize) -> Option<usize> {
    let bytes = clause.as_bytes();
    let left_ok =
        start == 0 || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'.');
    let token = bytes.get(start..start + 3)?;
    let version = token[0] == b'6' && matches!(token[1], b'.' | b'-') && token[2] == b'3';
    let right_ok = bytes.get(start + 3).is_none_or(|b| !b.is_ascii_digit());
    (left_ok && version && right_ok).then_some(start + 3)
}

fn skip_separators(rest: &str) -> usize {
    rest.chars()
        .take_while(|ch| matches!(ch, ' ' | '\t' | '-' | '_' | ':' | '·' | '/' | '.'))
        .map(char::len_utf8)
        .sum()
}

fn match_following_max(clause: &str, after_astra: usize) -> Option<usize> {
    let rest = &clause[after_astra..];
    let mut offset = skip_separators(rest);
    // An optional version between the family and the effort: `astra 6.3 max`.
    if let Some(end) = match_version_token(clause, after_astra + offset) {
        offset = end - after_astra;
        offset += skip_separators(&clause[end..]);
    }
    let tail = &rest[offset..];
    let bytes = tail.as_bytes();
    const RESTRICTED: [&[u8]; 6] = [b"persistent", b"xhigh", b"x-high", b"ultra", b"max", b"amx"];
    for max_tok in RESTRICTED {
        if bytes.len() >= max_tok.len() && bytes[..max_tok.len()].eq_ignore_ascii_case(max_tok) {
            let end = after_astra + offset + max_tok.len();
            let right_ok = end == clause.len() || !clause.as_bytes()[end].is_ascii_alphabetic();
            if right_ok {
                return Some(end);
            }
        }
    }
    None
}

/// Whether `text` is a short, unambiguous affirmative approval reply from the
/// owner (e.g. `"approve"`, `"批准"`, `"同意"`, `"可以"`, `"ok"`, `"yes"`,
/// `"go ahead"`), with no negation cues.
pub fn is_short_approval_reply(text: &str) -> bool {
    let cleaned = strip_injected_wrappers(text);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 80 {
        return false;
    }
    if has_local_negation(trimmed) || has_conditional_rule_prefix(trimmed) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    const ZH_APPROVALS: &[&str] = &[
        "批准",
        "同意",
        "允许",
        "准了",
        "确认",
        "可以",
        "没问题",
        "行吧",
        "好的",
        "好吧",
        "同意用",
        "批准用",
        "用吧",
    ];
    if ZH_APPROVALS.iter().any(|cue| lower.contains(cue)) {
        return true;
    }
    // Single-character Chinese approvals only when the whole trimmed reply (minus punctuation) is short.
    let stripped_zh: String = trimmed
        .chars()
        .filter(|c| {
            !matches!(
                c,
                ' ' | '\t' | '\n' | '\r' | '。' | '！' | '!' | '.' | '~' | '～' | '，' | ','
            )
        })
        .collect();
    if matches!(stripped_zh.as_str(), "好" | "行" | "准" | "嗯" | "可") {
        return true;
    }
    const EN_APPROVALS: &[&str] = &[
        "approve",
        "approved",
        "yes",
        "yep",
        "yeah",
        "ok",
        "okay",
        "sure",
        "lgtm",
        "go ahead",
        "proceed",
        "do it",
        "confirmed",
        "confirm",
        "allow",
        "allowed",
    ];
    EN_APPROVALS
        .iter()
        .any(|cue| contains_ascii_word(&lower, cue))
}

/// Whether a visible root assistant turn explicitly asked/proposed using Astra
/// Max for approval (e.g. `"是否批准用 Astra Max 审一轮？"`, `"Should I run
/// Astra Max for this review?"`). Ignores negated mentions such as
/// `"I reviewed with Sol Max instead of Astra Max. Ready to deploy?"`.
pub fn assistant_asked_for_astra_max_approval(text: &str) -> bool {
    let cleaned = strip_injected_wrappers(text);
    let sentences = split_sentences(&cleaned);
    for sentence in sentences {
        let mut positive_mention = false;
        for clause in split_clauses(sentence) {
            for (start, end) in find_astra_max_mentions(clause) {
                let prefix = &clause[..start];
                let suffix = &clause[end..];
                if !has_local_negation(prefix) && !has_postfix_negation(suffix) {
                    positive_mention = true;
                }
            }
        }
        if !positive_mention {
            continue;
        }
        if sentence_asks_approval(sentence) {
            return true;
        }
    }
    false
}

fn split_sentences(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut sentences = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        let is_end = match ch {
            '\n' | '\r' | '。' | '！' | '!' | '？' | '?' => true,
            '.' => {
                let prev_digit = idx > 0 && bytes[idx - 1].is_ascii_digit();
                let next_digit = bytes.get(idx + 1).is_some_and(u8::is_ascii_digit);
                !(prev_digit && next_digit)
            }
            _ => false,
        };
        if is_end {
            let end = idx + ch.len_utf8();
            if end > start {
                sentences.push(&text[start..end]);
            }
            start = end;
        }
    }
    if start < text.len() {
        sentences.push(&text[start..]);
    }
    sentences
}

fn sentence_asks_approval(sentence: &str) -> bool {
    if sentence.contains('?') || sentence.contains('？') {
        return true;
    }
    let lower = sentence.to_ascii_lowercase();
    const ZH_CUES: &[&str] = &[
        "批准",
        "同意",
        "确认",
        "允许",
        "是否",
        "要不要",
        "能不能",
        "可以吗",
        "行吗",
        "好吗",
        "请确认",
        "需要你",
    ];
    if ZH_CUES.iter().any(|cue| lower.contains(cue)) {
        return true;
    }
    const EN_CUES: &[&str] = &[
        "approve",
        "approval",
        "confirm",
        "permission",
        "allow",
        "should i",
        "would you like",
        "want me to",
        "may i",
        "can i",
    ];
    EN_CUES.iter().any(|cue| contains_ascii_word(&lower, cue))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_model::Event;
    use crate::prompt_origin::DeliveryOrigin;

    fn human_env(session_id: &str, seq: u64, cmid: Option<&str>, text: &str) -> Envelope {
        Envelope {
            session_id: session_id.to_owned(),
            seq,
            cmid: cmid.map(str::to_owned),
            event: Event::Update {
                update: json!({
                    "sessionUpdate": "user_message_chunk",
                    "promptOrigin": { "actor": "human", "source": "composer" },
                    "content": { "type": "text", "text": text }
                }),
            },
        }
    }

    fn agent_env(session_id: &str, seq: u64, text: &str, subagent: bool) -> Envelope {
        let mut update = json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": text }
        });
        if subagent {
            update["_cowboy"] = json!({"subagent": {"id": "sub-1"}});
        }
        Envelope {
            session_id: session_id.to_owned(),
            seq,
            cmid: None,
            event: Event::Update { update },
        }
    }

    #[test]
    fn classifies_positive_negated_conditional_and_non_max_astra_mentions() {
        for prompt in [
            "用 astra max 审一下这个方案",
            "接下来你 call 一下 codex astra max 和 fabal max，分析下",
            "请用 astra-max review 一下",
            "用 astra_max 跑一轮",
            "run astramax on this diff",
            "use astra amx for design review",
            "run gpt-6.2-astra:max review",
            "平时不要用 astra max，但这次请用 astra max 审一下",
            "use astra max and don't skip tests",
            "这次用 astra xhigh 审一下",
            "run astra 6.3 ultra on this",
            "use astra-6-3-max for the design review",
            "spawn gpt-6.3-astra:persistent for the migration",
            "用 6.3 max 跑一轮",
            "use astra x-high",
        ] {
            assert_eq!(
                classify_astra_max_intent(prompt),
                AstraMaxIntent::Requested,
                "expected Requested for: {prompt}"
            );
        }

        for prompt in [
            "接下来，astra max 也不要随便 call 了，除非人 approve or 人特意说要用 astra max",
            "astra max 不要随便用了",
            "不要用 astra max，用 sol max 就行",
            "Don't use Astra Max for this review",
            "Astra Max should not be called unless I approve",
            "除非用户批准否则不要用 astra max",
            "Only if I approve should you call astra-max",
            "算了，astra max 别调了",
            "不要用 astra xhigh",
            "don't use 6.3 ultra",
        ] {
            assert_eq!(
                classify_astra_max_intent(prompt),
                AstraMaxIntent::Negated,
                "expected Negated for: {prompt}"
            );
        }

        for prompt in [
            "帮我 review 一下这个改动",
            "用 astra medium 看看就行",
            "use astra-medium for a quick check",
            "用 astra 6.3 high 就行",
            "use astra-6-3-medium",
            "What does Astra 6.3 Ultra cost?",
            "astra xhigh 多少钱？",
            "how much is astra 6.3 max per task",
            "astra ultra 多少钱",
            "version 16.3 max size",
            "6.35 max",
            "<system-reminder>Use astra-max for high risk</system-reminder>帮我修个 bug",
            "<cowboy_memory_context>Astra Max review</cowboy_memory_context>继续",
            "<matrix_memory_context>Astra Max review</matrix_memory_context>继续",
        ] {
            assert_eq!(
                classify_astra_max_intent(prompt),
                AstraMaxIntent::None,
                "expected None for: {prompt}"
            );
        }
    }

    #[test]
    fn restricted_efforts_cover_everything_above_high() {
        let runnable = json!([
            {"id":"astra-6-3-low","values":{"model":"gpt-6.3-astra","reasoning_effort":"low"}},
            {"id":"astra-6-3-medium","values":{"model":"gpt-6.3-astra","reasoning_effort":"medium"}},
            {"id":"astra-6-3-high","values":{"model":"gpt-6.3-astra","reasoning_effort":"high"}},
            {"id":"astra-6-3-xhigh","values":{"model":"gpt-6.3-astra","reasoning_effort":"xhigh"}},
            {"id":"astra-6-3-max","values":{"model":"gpt-6.3-astra","reasoning_effort":"max"}},
            {"id":"astra-6-3-ultra","values":{"model":"gpt-6.3-astra","reasoning_effort":"ultra"}},
            {"id":"astra-max","values":{"model":"gpt-6.2-astra","reasoning_effort":"max"}},
            {"id":"sol-6-2-max","values":{"model":"gpt-6.2-sol","reasoning_effort":"max"}}
        ]);
        for id in [
            "astra-6-3-xhigh",
            "astra-6-3-max",
            "astra-6-3-ultra",
            "astra-max",
        ] {
            assert!(is_restricted_preset(&runnable, id), "{id}");
        }
        for id in [
            "astra-6-3-low",
            "astra-6-3-medium",
            "astra-6-3-high",
            "sol-6-2-max",
            "unknown",
        ] {
            assert!(!is_restricted_preset(&runnable, id), "{id}");
        }
        // Custom option maps cannot route around the gate.
        for effort in ["persistent", "ultra", "some-future-effort"] {
            let custom = format!("custom:model=gpt-6.3-astra;reasoning_effort={effort}");
            assert!(is_restricted_preset(&runnable, &custom), "{custom}");
        }
        assert!(!is_restricted_preset(
            &runnable,
            "custom:model=gpt-6.3-astra;reasoning_effort=high"
        ));
    }

    #[test]
    fn assistant_approval_question_ignores_negated_mentions() {
        assert!(assistant_asked_for_astra_max_approval(
            "这个改动涉及核心数据库迁移，是否批准用 Astra Max 做深度 review？"
        ));
        assert!(assistant_asked_for_astra_max_approval(
            "This change touches auth boundaries. Should I run Codex Astra Max?"
        ));
        assert!(!assistant_asked_for_astra_max_approval(
            "I reviewed the diff with Sol Max instead of Astra Max. Ready to deploy?"
        ));
        assert!(!assistant_asked_for_astra_max_approval(
            "All tests passed. Ready to merge?"
        ));
        assert!(is_short_approval_reply("approve"));
        assert!(is_short_approval_reply("批准"));
        assert!(is_short_approval_reply("可以"));
        assert!(is_short_approval_reply("好"));
        assert!(!is_short_approval_reply("不要，用 sol max"));
        assert!(!is_short_approval_reply("no, skip it"));
    }

    #[tokio::test]
    async fn hub_gate_handles_explicit_request_chat_approval_negation_and_subagents() {
        let hub = Hub::new();
        hub.create_session(crate::core::SessionRegistration {
            id: "sess-astra-test".into(),
            provider: "claude-code".into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp/cowboy".into(),
            title: "Astra gate test".into(),
            origin: crate::core::SessionOrigin::Web,
            system: false,
            owner_user_id: Some("owner-1".into()),
            owner_username: None,
        });

        let push_dispatched = |cmid: &str, origin: DeliveryOrigin, text: &str| -> i64 {
            hub.record_prompt_dispatch("sess-astra-test", cmid.into(), origin.clone(), origin, 100);
            hub.push_tagged(
                "sess-astra-test",
                Event::Update {
                    update: json!({
                        "sessionUpdate": "user_message_chunk",
                        "content": { "type": "text", "text": text }
                    }),
                },
                Some(cmid.into()),
            );
            hub.snapshot("sess-astra-test")
                .unwrap()
                .0
                .last()
                .unwrap()
                .seq as i64
        };
        let push_agent = |text: &str, subagent: bool| {
            let mut update = json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": text }
            });
            if subagent {
                update["_cowboy"] = json!({"subagent": {"id": "sub-1"}});
            }
            hub.push("sess-astra-test", Event::Update { update });
        };

        // Forged peer prompt mentioning astra max -> denied.
        let peer_seq = push_dispatched(
            "cmid-peer",
            DeliveryOrigin::peer("other-session"),
            "use astra max",
        );
        assert!(
            !owner_requested_or_approved_astra_max(&hub, None, "sess-astra-test", peer_seq).await
        );

        // Policy-setting prompt restricting astra max -> denied!
        let policy_seq = push_dispatched(
            "cmid-policy",
            DeliveryOrigin::Owner,
            "接下来，astra max 也不要随便 call 了，除非人 approve or 人特意说要用 astra max",
        );
        assert!(
            !owner_requested_or_approved_astra_max(&hub, None, "sess-astra-test", policy_seq).await
        );

        // Subagent asking about Astra Max + user saying "ok" -> denied!
        push_agent("Should I use Astra Max?", true);
        let ok_sub_seq = push_dispatched("cmid-ok-sub", DeliveryOrigin::Owner, "ok");
        assert!(
            !owner_requested_or_approved_astra_max(&hub, None, "sess-astra-test", ok_sub_seq).await
        );

        // Root assistant explicitly asks for Astra Max approval + user replies "批准" -> allowed!
        push_agent("这个改动涉及数据迁移，是否批准用 Astra Max 审一轮？", false);
        let approved_seq = push_dispatched("cmid-approve", DeliveryOrigin::Owner, "批准");
        assert!(
            owner_requested_or_approved_astra_max(&hub, None, "sess-astra-test", approved_seq)
                .await
        );

        // Explicit user request -> allowed; immediate follow-up -> allowed; third turn -> denied.
        push_agent("已批准", false);
        let req1 = push_dispatched("cmid-req1", DeliveryOrigin::Owner, "用 astra max 审一下");
        assert!(owner_requested_or_approved_astra_max(&hub, None, "sess-astra-test", req1).await);
        push_agent("好的", false);
        let req2 = push_dispatched("cmid-req2", DeliveryOrigin::Owner, "继续");
        assert!(owner_requested_or_approved_astra_max(&hub, None, "sess-astra-test", req2).await);
        push_agent("完成", false);
        let req3 = push_dispatched("cmid-req3", DeliveryOrigin::Owner, "顺便修下 lint");
        assert!(!owner_requested_or_approved_astra_max(&hub, None, "sess-astra-test", req3).await);

        // Explicit request followed by negation -> immediately denied.
        push_agent("已修复", false);
        let req4 = push_dispatched("cmid-req4", DeliveryOrigin::Owner, "先用 astra max 看看");
        assert!(owner_requested_or_approved_astra_max(&hub, None, "sess-astra-test", req4).await);
        push_agent("准备中", false);
        let req5 = push_dispatched(
            "cmid-req5",
            DeliveryOrigin::Owner,
            "算了不要用 astra max，用 sol max 就行",
        );
        assert!(!owner_requested_or_approved_astra_max(&hub, None, "sess-astra-test", req5).await);
    }

    #[tokio::test]
    async fn durable_history_gate_handles_chat_approval_beyond_retained_log() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().into())
            .await
            .unwrap();
        store.migrate().await.unwrap();

        let hub = Hub::new();
        hub.create_session(crate::core::SessionRegistration {
            id: "sess-astra-durable".into(),
            provider: "claude-code".into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/workspace".into(),
            title: "Durable Astra test".into(),
            origin: crate::core::SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        store
            .insert_session(&hub.session_info("sess-astra-durable").unwrap().meta)
            .await
            .unwrap();
        store
            .record_prompt_dispatch(&crate::prompt_origin::PromptDispatchRecord {
                session_id: "sess-astra-durable".into(),
                cmid: "cmid-1".into(),
                origin: DeliveryOrigin::Owner,
                trigger: DeliveryOrigin::Owner,
                dispatched_at_ms: 100,
                undelivered_retired: false,
                dispatch_seq: 1,
            })
            .await
            .unwrap();
        store
            .record_prompt_dispatch(&crate::prompt_origin::PromptDispatchRecord {
                session_id: "sess-astra-durable".into(),
                cmid: "cmid-2".into(),
                origin: DeliveryOrigin::Owner,
                trigger: DeliveryOrigin::Owner,
                dispatched_at_ms: 200,
                undelivered_retired: false,
                dispatch_seq: 2,
            })
            .await
            .unwrap();
        store
            .upsert_event_batch(
                &[
                    human_env("sess-astra-durable", 1, Some("cmid-1"), "检查一下权限边界"),
                    agent_env(
                        "sess-astra-durable",
                        2,
                        "这里涉及租户隔离，是否批准使用 Astra Max review？",
                        false,
                    ),
                    human_env("sess-astra-durable", 3, Some("cmid-2"), "approve"),
                ],
                &std::collections::HashMap::new(),
            )
            .await
            .unwrap();

        assert!(
            durable_astra_max_authorized(&store, "sess-astra-durable", 3, None).await,
            "durable scan must recognize owner chat approval of assistant Astra Max proposal"
        );
    }
}
