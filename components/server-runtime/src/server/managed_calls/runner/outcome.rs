//! Terminal outcomes, telemetry and result notification for managed calls.

use std::time::Duration;

use serde_json::{Value, json};

use super::{AppState, Step, Store, advance_record, deliver_images, output_schema, result_value};
use crate::core::{Hub, ManagedTurn, SessionMeta, WorkOwner};
use crate::managed_calls::lifecycle::{CallError, Record, State};
use crate::store::agent_api_operations::peer_watches::PeerWatch;
use crate::store::eval_facts::{
    Family,
    capture::{
        self,
        observations::{Delegation, Observation, SessionContext},
    },
};

const CYBER_FLAG_PREFIX: &str = "This content was flagged for possible cybersecurity risk.";

pub(crate) fn provider_refusal(final_text: &str) -> Option<&'static str> {
    let text = final_text.trim();
    (text.len() <= 2048 && text.starts_with(CYBER_FLAG_PREFIX)).then_some("cyber_flag")
}

pub(super) async fn finish_turn(
    state: &AppState,
    store: &Store,
    record: &Record,
    turn: &ManagedTurn,
    stop_reason: &str,
) -> Step {
    // A transient read failure is retried: without the input a schema
    // round's unchecked text could be recorded as completed.
    let Ok(request) = store
        .managed_call_input(&record.placement.parent_session_id, &record.call_id)
        .await
    else {
        return Step::Wait(Duration::from_secs(1));
    };
    let release = request
        .as_ref()
        .is_some_and(super::super::release::requested);
    let wants_schema = release
        || request
            .as_ref()
            .is_some_and(|request| output_schema(request).is_some());
    let code = stop_code(stop_reason);
    let refusal = if code == "completed" {
        provider_refusal(&turn.final_text)
    } else {
        None
    };
    let parsed = (wants_schema && code == "completed" && refusal.is_none())
        .then(|| serde_json::from_str::<Value>(turn.final_text.trim()).ok())
        .flatten();
    let scoped_review = release
        || request.as_ref().is_some_and(|request| {
            request
                .labels
                .contains_key(crate::managed_calls::review::BASE)
        });
    let incomplete_review = scoped_review
        && parsed.as_ref().is_none_or(|value| {
            value.get("review_complete") != Some(&Value::Bool(true))
                || !matches!(
                    value["verdict"].as_str(),
                    Some("approve" | "needs-attention")
                )
        });
    let mut result = result_value(&turn.final_text, stop_reason, parsed.as_ref());
    let binding_error = if release {
        super::super::release::bind(record, &mut result)
    } else {
        None
    };
    // A structured review whose verdict was dropped for size is never
    // completed, whether or not it is base-scoped.
    let truncated_review = (scoped_review || (wants_schema && record.purpose.is_review()))
        && result["truncated"] == true;
    if let Some(usage) = turn.usage {
        result["usage"] = json!(usage);
    }
    if let Some(request) = &request {
        super::super::history::annotate(state, record, request, &mut result).await;
    }
    if refusal.is_none()
        && record.purpose.is_image()
        && let Some(failure) = turn
            .generated_images
            .iter()
            .find_map(crate::managed_calls::media::quota_failure)
    {
        result["native_failure"] = failure;
    }
    let image_error = if refusal.is_none() && record.purpose.is_image() && code == "completed" {
        match deliver_images(state, store, record, &turn.generated_images).await {
            Ok(artifacts) => {
                result["artifacts"] = json!(artifacts);
                None
            }
            Err(code) => Some(code),
        }
    } else {
        None
    };
    let error = completion_error(
        refusal,
        truncated_review,
        image_error,
        wants_schema && parsed.is_none(),
        incomplete_review,
    )
    .or(binding_error);
    let outcome = move |next: &mut Record| {
        next.result = Some(result);
        apply_turn_outcome(next, code, error);
    };
    let committed = if release {
        let mut candidate = record.clone();
        outcome(&mut candidate);
        let approval = match super::super::release::before_terminal(&candidate, &turn.final_text) {
            Ok(approval) => approval,
            Err(cause) => {
                if let Err(step) = journal_failure(record, &mut candidate, &cause) {
                    return step;
                }
                false
            }
        };
        advance_record(state, store, record, move |next| *next = candidate)
            .await
            .filter(|_| approval)
    } else {
        advance_record(state, store, record, outcome).await
    };
    if release
        && let Some(done) = committed
        && let Err(cause) = super::super::release::commit_approval(&done, &turn.final_text)
    {
        tracing::warn!(%cause,call=%done.call_id,"release review did not produce a usable journal entry");
    }
    Step::Again
}

fn journal_failure(
    previous: &Record,
    next: &mut Record,
    cause: &anyhow::Error,
) -> Result<(), Step> {
    use std::io::ErrorKind;
    let stopping = previous.cancel_requested_at_ms.is_some()
        || previous.state == State::Stopping
        || next.state == State::Cancelled;
    let retry = !stopping
        && cause
            .chain()
            .filter_map(|e| e.downcast_ref::<std::io::Error>())
            .any(|e| {
                matches!(
                    e.kind(),
                    ErrorKind::StorageFull
                        | ErrorKind::QuotaExceeded
                        | ErrorKind::Interrupted
                        | ErrorKind::WouldBlock
                        | ErrorKind::TimedOut
                )
            });
    tracing::warn!(%cause,call=%previous.call_id,retry,"release review journal unavailable");
    if retry {
        return Err(Step::Wait(Duration::from_secs(1)));
    }
    next.state = State::Failed;
    next.error = Some(CallError::new(
        "release_review_journal_failed",
        Some("Could not record this review. It cannot authorize signing.".into()),
    ));
    Ok(())
}

fn completion_error(
    refusal: Option<&'static str>,
    truncated_review: bool,
    image_error: Option<&'static str>,
    invalid_structured_output: bool,
    incomplete_review: bool,
) -> Option<CallError> {
    if let Some(detail) = refusal {
        return Some(CallError::new("refusal", Some(detail.to_owned())));
    }
    let code = if truncated_review {
        "review_output_truncated"
    } else if let Some(code) = image_error {
        code
    } else if invalid_structured_output {
        "structured_output_invalid"
    } else if incomplete_review {
        "review_incomplete"
    } else {
        return None;
    };
    Some(CallError::new(code, None))
}

fn apply_turn_outcome(next: &mut Record, code: &str, completion_error: Option<CallError>) {
    match code {
        "completed" => {
            // Completion wins a stop race: keep the actual result.
            next.state = if completion_error.is_some() {
                State::Failed
            } else {
                State::Completed
            };
            if let Some(error) = completion_error {
                next.error = Some(error);
            }
        }
        "cancelled" if next.state == State::Stopping => next.state = State::Cancelled,
        "cancelled" if next.cancel_requested_at_ms.is_some() => next.state = State::Stopping,
        code => {
            next.state = State::Failed;
            next.error = Some(CallError::new(code, None));
        }
    }
}

pub(in crate::server::managed_calls) fn record(record: &Record, hub: &Hub) {
    if !record.state.terminal() {
        return;
    }
    if capture::enabled() {
        let info = hub.session_info(&record.placement.parent_session_id);
        capture_finished(
            record,
            info.as_ref().map(|info| &info.meta),
            Observation::emit,
        );
    }
    let result = record.result.as_ref();
    let usage = result.map(|result| &result["usage"]);
    let tokens = |key: &str| {
        usage
            .and_then(|usage| usage[key].as_u64())
            .unwrap_or_default()
    };
    let configuration = record.configuration.as_ref();
    let option = |key: &str| {
        configuration
            .and_then(|values| values.get(key))
            .map_or("", String::as_str)
    };
    let duration_ms = record
        .started_at_ms
        .zip(record.finished_at_ms)
        .map(|(started, finished)| (finished - started).max(0));
    let effort = if option("reasoning_effort").is_empty() {
        option("effort")
    } else {
        option("reasoning_effort")
    };
    let reused = result
        .and_then(|r| r.pointer("/reused_from/call_id"))
        .is_some();
    tracing::info!(
        event_name = signal_codes::SignalCode::CowboyCallFinished.as_str(),
        call_id = %record.call_id,
        parent_session_id = %record.placement.parent_session_id,
        provider = %record.provider,
        purpose = ?record.purpose,
        preset = record.preset.as_deref().unwrap_or(""),
        model = option("model"),
        effort,
        state = ?record.state,
        error = record.error.as_ref().map_or("", |error| error.code.as_str()),
        error_detail = record.error.as_ref().and_then(|error| error.detail.as_deref()),
        reused,
        queue_wait_ms = record.started_at_ms.map(|started| (started - record.created_at_ms).max(0)),
        duration_ms,
        total_tokens = tokens("total_tokens"),
        input_tokens = tokens("input_tokens"),
        cached_input_tokens = tokens("cached_input_tokens"),
        uncached_input_tokens = tokens("uncached_input_tokens"),
        output_tokens = tokens("output_tokens"),
        reasoning_tokens = tokens("reasoning_tokens"),
        "call finished"
    );
    if !record.purpose.is_review() {
        return;
    }
    let structured = result.map(|result| &result["structured"]);
    let findings = structured.and_then(|structured| structured["findings"].as_array());
    let severity = |level: &str| {
        findings.map(|all| all.iter().filter(|f| f["severity"] == level).count() as u64)
    };
    // Only the standard verdicts: a custom schema may put prose there.
    let verdict = structured
        .and_then(|s| s["verdict"].as_str())
        .map(|verdict| match verdict {
            "approve" | "needs-attention" | "incomplete" => verdict,
            _ => "other",
        });
    tracing::info!(
        event_name = signal_codes::SignalCode::CowboyReviewFinished.as_str(),
        call_id = %record.call_id,
        parent_session_id = %record.placement.parent_session_id,
        provider = %record.provider,
        purpose = ?record.purpose,
        state = ?record.state,
        error = record.error.as_ref().map_or("", |error| error.code.as_str()),
        preset = record.preset.as_deref().unwrap_or(""),
        model = option("model"),
        effort,
        risk = record
            .labels
            .get(crate::managed_calls::review::RISK)
            .map_or("undeclared", String::as_str),
        reused,
        total_tokens = tokens("total_tokens"),
        input_tokens = tokens("input_tokens"),
        cached_input_tokens = tokens("cached_input_tokens"),
        uncached_input_tokens = tokens("uncached_input_tokens"),
        output_tokens = tokens("output_tokens"),
        reasoning_tokens = tokens("reasoning_tokens"),
        duration_ms,
        verdict,
        review_complete = structured.and_then(|s| s["review_complete"].as_bool()),
        findings = findings.map(|all| all.len() as u64),
        critical = severity("critical"),
        high = severity("high"),
        medium = severity("medium"),
        low = severity("low"),
        completed = record.state == State::Completed,
        "review finished"
    );
}

fn call_context(record: &Record, parent: Option<&SessionMeta>) -> SessionContext {
    let mut context = parent.map_or_else(
        || SessionContext::identified(&record.placement.parent_session_id),
        SessionContext::from_meta,
    );
    let option = |key: &str| record.configuration.as_ref()?.get(key).cloned();
    context.envelope.provider = Some(record.provider.clone());
    context.envelope.provider_version = record.provider_version.clone();
    context.envelope.account_id = record
        .provider_account_id
        .as_ref()
        .map(|id| id.as_str().to_owned());
    context.envelope.model = option("model");
    context.envelope.effort = option("reasoning_effort").or_else(|| option("effort"));
    context.envelope.machine_id = Some(record.placement.machine_id.clone());
    context.workspace_id = Some(record.placement.workspace_id.clone());
    context.provider_generation_digest = record.provider_generation_digest.clone();
    context
}

fn capture_finished(
    record: &Record,
    parent: Option<&SessionMeta>,
    mut emit: impl FnMut(Observation),
) {
    if !record.state.terminal() {
        return;
    }
    let at = record.finished_at_ms.unwrap_or(record.updated_at_ms);
    let context = call_context(record, parent);
    let result = record.result.as_ref();
    let usage = |key: &str| result?.get("usage")?.get(key)?.as_u64();
    let structured = result
        .filter(|_| record.purpose.is_review())
        .and_then(|result| result.get("structured"));
    let findings = structured.and_then(|value| value["findings"].as_array());
    if let Some(observation) = (Delegation {
        purpose: Some(record.purpose),
        preset: record.preset.as_deref(),
        risk: record
            .labels
            .get(crate::managed_calls::review::RISK)
            .map(String::as_str),
        state: Some(record.state.code()),
        error_code: record.error.as_ref().map(|error| error.code.as_str()),
        verdict: Some(
            structured
                .and_then(|value| value["verdict"].as_str())
                .unwrap_or("none"),
        ),
        total_tokens: usage("total_tokens"),
        uncached_input: usage("uncached_input_tokens"),
        output: usage("output_tokens"),
        wall_ms: record
            .started_at_ms
            .zip(record.finished_at_ms)
            .map(|(started, finished)| finished.saturating_sub(started).max(0)),
        findings: findings.map(Vec::len),
    })
    .observe("finished", Some(&record.call_id), at, context.clone())
    {
        emit(observation);
    }
    for (index, finding) in findings.into_iter().flatten().enumerate() {
        if let Some(observation) =
            finding_fact(&record.call_id, context.clone(), at, index, finding)
        {
            emit(observation);
        }
    }
}

fn finding_fact(
    call_id: &str,
    context: SessionContext,
    at: i64,
    index: usize,
    finding: &Value,
) -> Option<Observation> {
    let severity = finding.get("severity")?.as_str()?;
    let mut observation = Observation::new(Family::ReviewFinding, at, &(call_id, index), context)?;
    let path = finding["file"].as_str().filter(|path| !path.is_empty());
    let line_start = finding["line_start"].as_i64().filter(|&line| line > 0);
    let line_end = finding["line_end"]
        .as_i64()
        .filter(|end| line_start.is_some_and(|start| *end >= start));
    observation.dim("severity", severity);
    observation.boolean("has_location", path.is_some());
    observation.finding_path(path);
    observation.measure("line_start", line_start);
    observation.measure("line_end", line_end);
    Some(observation)
}

fn executor_context(hub: &Hub, watch: &PeerWatch, provider: &str) -> SessionContext {
    let mut context = hub
        .session_info(&watch.sender)
        .map_or_else(
            || SessionContext::identified(&watch.sender),
            |info| SessionContext::from_meta(&info.meta),
        )
        .target_provider(provider);
    if let Some(target_info) = hub.session_info(&watch.target) {
        let meta = &target_info.meta;
        let last_usage = meta
            .usage
            .as_ref()
            .and_then(|usage| serde_json::to_value(usage).ok());
        let config_options = hub
            .config_options(&watch.target)
            .or_else(|| hub.persisted_config_options(&watch.target));
        let config_preferences = hub.config_preferences(&watch.target);
        context.envelope.provider_version =
            (!meta.provider_version.is_empty()).then(|| meta.provider_version.clone());
        context.envelope.account_id = (!meta.provider_account_id.is_default())
            .then(|| meta.provider_account_id.as_str().to_owned());
        context.envelope.model = crate::store::turn_cache_facts::extract_session_model(
            last_usage.as_ref(),
            config_preferences.as_ref(),
            config_options.as_ref(),
        )
        .or_else(|| {
            config_preferences
                .as_ref()
                .and_then(|prefs| prefs.get("model"))
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        });
        context.envelope.effort = config_preferences.as_ref().and_then(|prefs| {
            ["reasoning_effort", "effort"].into_iter().find_map(|key| {
                prefs
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
            })
        });
        context.envelope.machine_id =
            (!meta.machine_id.is_empty()).then(|| meta.machine_id.clone());
        context.provider_generation_digest = (!meta.provider_generation_digest.is_empty())
            .then(|| meta.provider_generation_digest.clone());
    }
    context
}

fn executor_observation(
    hub: &Hub,
    watch: &PeerWatch,
    provider: &str,
    preset: Option<&str>,
    outcome: &str,
    usage: Option<crate::agent_model::TurnUsage>,
    observed_at_ms: i64,
) -> Option<Observation> {
    let context = executor_context(hub, watch, provider);
    let state = match outcome {
        "finished" | "ended" => "completed",
        "refused" => "refused",
        "withdrawn" => "cancelled",
        _ => "failed",
    };
    let wall_ms = (watch.started_at_ms > 0)
        .then(|| observed_at_ms.saturating_sub(watch.started_at_ms).max(0));
    Delegation {
        preset,
        state: Some(state),
        error_code: (outcome == "refused").then_some("refusal"),
        total_tokens: usage.map(|usage| usage.total_tokens),
        uncached_input: usage.and_then(|usage| usage.uncached_input_tokens),
        output: usage.map(|usage| usage.output_tokens),
        wall_ms,
        ..Delegation::default()
    }
    .observe(
        "finished",
        Some(&(&watch.target, &watch.prompt)),
        observed_at_ms,
        context,
    )
}

/// Legacy executor watches finish at the peer notice settlement. Use the
/// target and original prompt as the stable delegation identity.
pub(in crate::server) fn record_executor(
    hub: &Hub,
    watch: &PeerWatch,
    provider: &str,
    preset: Option<&str>,
    outcome: &str,
    detail: Option<&str>,
    usage: Option<crate::agent_model::TurnUsage>,
) {
    tracing::info!(
        event_name = signal_codes::SignalCode::CowboyDelegationFinished.as_str(),
        provider,
        preset = preset.unwrap_or(""),
        outcome,
        detail,
        usage_measured = usage.is_some(),
        total_tokens = usage.map(|usage| usage.total_tokens),
        input_tokens = usage.map(|usage| usage.input_tokens),
        cached_input_tokens = usage.and_then(|usage| usage.cached_input_tokens),
        uncached_input_tokens = usage.and_then(|usage| usage.uncached_input_tokens),
        output_tokens = usage.map(|usage| usage.output_tokens),
        reasoning_tokens = usage.and_then(|usage| usage.reasoning_tokens),
        "executor finished"
    );
    if !capture::enabled() {
        return;
    }
    let observed_at_ms = chrono::Utc::now().timestamp_millis();
    if let Some(observation) =
        executor_observation(hub, watch, provider, preset, outcome, usage, observed_at_ms)
    {
        observation.emit();
    }
}

/// Queue the parent's opted-in completion notice. A parent that is gone or
/// closing gets none; the durable completion ledger and call-scoped id absorb
/// repeated submissions across restarts and native session rollover.
pub(in crate::server::managed_calls) async fn notify_parent(
    state: &std::sync::Arc<super::AppState>,
    record: &Record,
) {
    super::super::leased::ended(state, record);
    notify_parent_in(&state.hub, state.store.as_ref(), record).await;
}

pub(in crate::server::managed_calls) async fn notify_parent_in(
    hub: &crate::core::Hub,
    store: Option<&crate::store::Store>,
    record: &Record,
) {
    if !super::super::wait_observation::wants_notice(record)
        || hub.work_owner(&record.placement.parent_session_id) != WorkOwner::Hub
    {
        return;
    }
    // A call in the ledger told its parent together with its end.
    if let Some(store) = store
        && !matches!(store.calls_tell_themselves().await, Ok(false))
    {
        return;
    }
    let parent = &record.placement.parent_session_id;
    if let Err(error) = hub.ensure_resident(parent, "managed_call_outcome").await {
        tracing::warn!(%error, "completion notice recipient hydration failed");
        return;
    }
    let cmid = crate::store::completion_id_for_call(&record.call_id);
    // Finding 12: serialize delivery-state check and Hub enqueue with result
    // consumption and non-delivery requeues under `pending_commit_lock`.
    let _commit_guard = hub.pending_commit_lock(parent).await;
    if let Some(store) = store
        && let Ok(Some(delivery)) = store.call_notice_delivery(parent, &record.call_id).await
        && (delivery.state != crate::store::NoticeDeliveryState::Enqueued
            || delivery.dispatch_started_at_ms.is_some())
    {
        return;
    }
    if hub
        .session_info(parent)
        .is_none_or(|info| info.meta.closing)
    {
        crate::logs::wait_cache::record_notice_admission(parent, Some(&cmid), "parent_unavailable");
        if let Some(store) = store {
            let now = chrono::Utc::now().timestamp_millis();
            let _ = store
                .mark_call_notice_unknown(parent, &cmid, "parent_unavailable", None, now)
                .await;
        }
        return;
    }
    crate::server::cache_metrics_api::heartbeat::call_notice(hub, parent, &cmid);
    hub.submit_call_notice(parent, &record.call_id, super::call_notice(record));
}

/// Reading a terminal Call result confirms consumption durably before
/// withdrawing any still-queued untouched completion notice.
pub(in crate::server::managed_calls) async fn on_result_read_in(
    hub: &crate::core::Hub,
    store: Option<&crate::store::Store>,
    record: &Record,
) -> anyhow::Result<()> {
    let parent = &record.placement.parent_session_id;
    // An actor is asked for its notice (`leased::result_read`).
    if !record.state.terminal()
        || !super::super::wait_observation::wants_notice(record)
        || hub.work_owner(parent) != WorkOwner::Hub
    {
        return Ok(());
    }
    let completion_id = crate::store::completion_id_for_call(&record.call_id);
    // Finding 12: serialize durable consumption and exact queue removal with
    // non-delivery requeues and runner admission under `pending_commit_lock`.
    let _commit_guard = hub.pending_commit_lock(parent).await;
    if let Some(store) = store {
        let now = chrono::Utc::now().timestamp_millis();
        store
            .mark_call_notice_consumed_for_result_read(parent, &record.call_id, &completion_id, now)
            .await?;
    }
    hub.clear_all_notice_claims(parent, &completion_id);
    let _ = hub.remove_queued_by_cmid(parent, &completion_id);
    Ok(())
}

/// Build the Call envelope and attach durable completion-delivery state when
/// the Call opted into `notify: "parent"`.
pub(in crate::server::managed_calls) async fn envelope_with_notice(
    state: &super::AppState,
    record: &Record,
) -> serde_json::Value {
    let mut value = super::super::coordinator::envelope(record);
    if super::super::wait_observation::wants_notice(record)
        && let Some(store) = &state.store
        && let Ok(Some(delivery)) = store
            .call_notice_delivery(&record.placement.parent_session_id, &record.call_id)
            .await
    {
        value["notice_delivery"] = serde_json::json!(delivery);
    }
    value
}

/// The call outcome code of a child turn's stop reason.
pub(in crate::server::managed_calls) fn stop_code(stop_reason: &str) -> &'static str {
    match stop_reason.to_ascii_lowercase().replace('_', "").as_str() {
        "endturn" | "done" => "completed",
        "cancelled" | "canceled" => "cancelled",
        "refusal" => "refusal",
        "maxtokens" => "max_tokens",
        "maxturnrequests" => "max_turn_requests",
        _ => "provider_error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_calls::Purpose;
    use std::sync::Mutex;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id};

    #[test]
    fn review_record_journal_retry_stops_and_keeps_text() {
        let mut previous = call(Purpose::Review);
        let mut next = previous.clone();
        next.result = Some(json!({"text":"original"}));
        let full = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::StorageFull));
        assert!(matches!(
            journal_failure(&previous, &mut next, &full),
            Err(Step::Wait(_))
        ));
        for failure in [
            anyhow::anyhow!("unknown review"),
            std::io::Error::from(std::io::ErrorKind::PermissionDenied).into(),
        ] {
            journal_failure(&previous, &mut next, &failure).unwrap();
            assert_eq!(next.state, State::Failed);
        }
        previous.cancel_requested_at_ms = Some(1);
        next.state = State::Stopping;
        journal_failure(&previous, &mut next, &full).unwrap();
        assert_eq!(next.state, State::Failed);
        assert_eq!(next.result.unwrap()["text"], "original");
    }

    fn call(purpose: Purpose) -> Record {
        serde_json::from_value(json!({
            "schema":1,"call_id":"call-1","request_id":"op","request_digest":"digest",
            "provider":"codex","purpose":purpose,"access":"read-only","labels":{},
            "placement":{"service_id":"s","parent_session_id":"p","parent_revision":"r",
                "machine_id":"m","workspace_id":"w","cwd":"/workspace"},
            "child_session_id":"child","state":"running","revision":1,
            "created_at_ms":1,"updated_at_ms":2,"started_at_ms":2
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn managed_call_outcome_persists_finished_and_review_findings_with_deterministic_ids() {
        use crate::store::eval_facts::{EvalFact, EvalLane, EvalsMode, capture::EvalCapture};

        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().into())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store.set_evals_mode(EvalsMode::Monitor);
        let capture = EvalCapture::new(store.clone(), EvalsMode::Monitor);
        let mut call = call(Purpose::Review);
        capture_finished(&call, None, |_| {
            panic!("an in-flight call has no terminal facts")
        });

        call.state = State::Completed;
        call.finished_at_ms = Some(8);
        call.result = Some(json!({
            "usage": {"total_tokens": 22, "output_tokens": 7},
            "structured": {
                "verdict": "needs-attention",
                "findings": [
                    {"severity": "high", "file": "private/file.rs", "line_start": 9, "line_end": 12, "body": "private prose"},
                    {"severity": "new-severity", "file": "", "line_start": 0, "line_end": 0}
                ]
            }
        }));
        let expected = [
            EvalFact::new(
                Family::Delegation,
                EvalLane::Capture,
                8,
                &("call-1", "finished"),
            )
            .unwrap(),
            EvalFact::new(Family::ReviewFinding, EvalLane::Capture, 8, &("call-1", 0)).unwrap(),
            EvalFact::new(Family::ReviewFinding, EvalLane::Capture, 8, &("call-1", 1)).unwrap(),
        ];
        for updated in [8, 9] {
            call.updated_at_ms = updated;
            let mut index = 0;
            capture_finished(&call, None, |item| {
                let fact = item.as_fact();
                assert_eq!(fact.fact_id, expected[index].fact_id);
                assert_eq!(fact.observed_at_ms, 8);
                match index {
                    0 => {
                        assert_eq!(fact.dims["verdict"], "needs-attention");
                        assert_eq!(fact.measures["total_tokens"], 22);
                        assert!(!fact.measures.contains_key("uncached_input"));
                    }
                    1 => {
                        assert_eq!(fact.dims["has_location"], true);
                        assert_eq!(fact.measures["line_start"], 9);
                        assert!(!format!("{fact:?}").contains("private"));
                    }
                    2 => {
                        assert_eq!(fact.dims["severity"], "other");
                        assert_eq!(fact.dims["has_location"], false);
                        assert!(fact.measures.is_empty());
                    }
                    _ => panic!("unexpected extra fact"),
                }
                capture.emit_observation(item);
                index += 1;
            });
            assert_eq!(index, expected.len());
        }
        capture.flush().await;
        let ledger = store.eval_health_counts(0).await.unwrap();
        assert_eq!(ledger.facts[&Family::Delegation], 1);
        assert_eq!(ledger.facts[&Family::ReviewFinding], 2);
        assert_eq!(capture.counts().dropped, 0);
    }

    #[test]
    fn managed_calls_classify_cyber_flags_before_completion_errors() {
        let text = format!("  {CYBER_FLAG_PREFIX}\nFurther details.  ");
        for purpose in [
            Purpose::Analysis,
            Purpose::Review,
            Purpose::DesignReview,
            Purpose::ImageGenerate,
            Purpose::ImageEdit,
        ] {
            let mut call = call(purpose);
            let error = completion_error(
                provider_refusal(&text),
                false,
                purpose.is_image().then_some("image_missing"),
                purpose.is_review(),
                purpose.is_review(),
            );
            apply_turn_outcome(&mut call, stop_code("EndTurn"), error);
            assert_eq!(call.state, State::Failed);
            assert_eq!(
                call.error,
                Some(CallError::new("refusal", Some("cyber_flag".into())))
            );
        }
        assert_eq!(
            completion_error(provider_refusal(&text), true, None, true, true)
                .unwrap()
                .code,
            "refusal"
        );
        assert_eq!(result_value(&text, "EndTurn", None)["text"], text);
    }

    #[test]
    fn managed_calls_keep_other_invalid_json_and_bound_flag_detection() {
        let invalid = "{invalid json";
        let error = completion_error(
            provider_refusal(invalid),
            false,
            None,
            serde_json::from_str::<Value>(invalid).is_err(),
            true,
        );
        let mut call = call(Purpose::Review);
        apply_turn_outcome(&mut call, "completed", error);
        assert_eq!(call.state, State::Failed);
        assert_eq!(
            call.error,
            Some(CallError::new("structured_output_invalid", None))
        );

        let limit = format!(
            "{CYBER_FLAG_PREFIX}{}",
            "x".repeat(2048 - CYBER_FLAG_PREFIX.len())
        );
        assert_eq!(provider_refusal(&limit), Some("cyber_flag"));
        assert_eq!(provider_refusal(&format!("{limit}x")), None);
        assert_eq!(
            provider_refusal(&format!("Quoted: {CYBER_FLAG_PREFIX}")),
            None
        );
    }

    struct FinishedEvents<'a>(&'a Mutex<Vec<String>>);

    impl Visit for FinishedEvents<'_> {
        fn record_str(&mut self, field: &Field, value: &str) {
            if field.name() == "event_name" {
                self.0.lock().unwrap().push(value.to_owned());
            }
        }

        fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
    }

    impl tracing::Subscriber for FinishedEvents<'static> {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn event(&self, event: &tracing::Event<'_>) {
            event.record(&mut FinishedEvents(self.0));
        }

        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _: &Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    #[test]
    fn managed_calls_emit_one_finished_event_per_terminal_purpose() {
        static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let hub = Hub::new();
        tracing::subscriber::with_default(FinishedEvents(&EVENTS), || {
            for purpose in [
                Purpose::Analysis,
                Purpose::Review,
                Purpose::DesignReview,
                Purpose::ImageGenerate,
                Purpose::ImageEdit,
            ] {
                let mut call = call(purpose);
                record(&call, &hub);
                assert!(EVENTS.lock().unwrap().is_empty());
                for state in [State::Completed, State::Failed, State::Cancelled] {
                    call.state = state;
                    call.finished_at_ms = Some(3);
                    record(&call, &hub);
                    let mut expected = vec!["cowboy.call.finished"];
                    if purpose.is_review() {
                        expected.push("cowboy.review.finished");
                    }
                    assert_eq!(std::mem::take(&mut *EVENTS.lock().unwrap()), expected);
                }
            }
        });
    }

    #[test]
    fn executor_observation_populates_wall_ms_and_target_model() {
        use crate::core::{SessionOrigin, SessionRegistration};
        let hub = Hub::new();
        let reg = |id: &str, provider: &str| SessionRegistration {
            id: id.into(),
            provider: provider.into(),
            provider_account_id: Default::default(),
            provider_version: "1.2.3".into(),
            provider_generation_digest: "gen-1".into(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/fixture".into(),
            title: String::new(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some("owner".into()),
            owner_username: None,
        };
        hub.create_session(reg("sess-parent", "claude-code"));
        hub.create_session(reg("sess-exec", "codex"));
        hub.set_config_options(
            "sess-exec",
            json!([{"id": "model", "currentValue": "gpt-6.3-astra"}]),
        );
        hub.set_config_preference("sess-exec", "model".into(), json!("gpt-6.3-astra"))
            .unwrap();
        hub.set_config_preference("sess-exec", "reasoning_effort".into(), json!("medium"))
            .unwrap();
        let watch = PeerWatch {
            sender: "sess-parent".into(),
            target: "sess-exec".into(),
            prompt: "p-1".into(),
            owner: Some("owner".into()),
            kind: "executor".into(),
            started_at_ms: 10_000,
            generation: "g-1".into(),
            sender_created_at_ms: None,
            target_created_at_ms: None,
            terminal: None,
            reminders: String::new(),
        };
        let obs = executor_observation(
            &hub,
            &watch,
            "codex",
            Some("astra-6-3-medium"),
            "finished",
            None,
            14_250,
        )
        .expect("delegation observation");
        let fact = obs.as_fact();
        assert_eq!(fact.envelope.provider.as_deref(), Some("codex"));
        assert_eq!(fact.envelope.model.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(fact.envelope.effort.as_deref(), Some("medium"));
        assert_eq!(fact.envelope.provider_version.as_deref(), Some("1.2.3"));
        assert_eq!(fact.measures["wall_ms"], 4_250);
    }
}
