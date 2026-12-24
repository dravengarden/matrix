//! Long-running Controller tasks: the store writer, prompt dispatcher,
//! lifecycle incidents, component convergence and generation retention.

mod auth_retention;
pub use auth_retention::retire_auth_generations;
mod clear_settlement;
pub use clear_settlement::CLEAR_OUTCOME_UNKNOWN;
pub(in crate::server) mod dispatch;
mod in_flight_writes;
mod provider_reload_writes;
mod store_writer;
mod wakeup_writes;

use super::*;
#[cfg(test)]
pub use dispatch::retain_failed_dispatch;
pub use dispatch::{dispatch_preflight, run_dispatcher};
use in_flight_writes::{apply_in_flight_store_write, apply_update_pending_in_flight};
use provider_reload_writes::{
    retry_mark_reload_stop_attempted_write, retry_reload_provider_with_rollback_write,
    retry_rollback_provider_write,
};
pub use store_writer::moved_lane;
#[cfg(test)]
pub use store_writer::{apply_store_batch, run_store_writer};
pub use store_writer::{
    run_store_writer_with_acks, run_store_writer_with_floors, run_store_writer_with_lane,
};

/// Converge signed automatic components continuously instead of only at a
/// Machine's welcome. Every dispatch here is the same signed record, the same
/// Reconcile command and the same Machine-side verification a person would
/// trigger by hand; what this loop adds is that nobody has to.
pub async fn run_component_convergence(
    state: Arc<AppState>,
    machine_snapshots: MachineSnapshots,
    mut shutdown: watch::Receiver<bool>,
) {
    let policy = crate::machine_convergence::ConvergencePolicy::default();
    let mut was_frozen = false;
    loop {
        tokio::select! {
            () = tokio::time::sleep(MACHINE_CONVERGENCE_INTERVAL) => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
        if *shutdown.borrow() {
            break;
        }
        match state.desired_machine_components.reload(now_ms()) {
            Ok(Some(generation)) => {
                tracing::info!(generation, "desired Machine component set reloaded");
            }
            Ok(None) => {}
            Err(error) => {
                // The last accepted set stays in force; convergence continues
                // against it rather than against a half-read file.
                tracing::error!(%error, "rejected the Machine component manifest");
            }
        }
        match state.desired_machine_plugins.reload(now_ms()) {
            Ok(Some(generation)) => {
                tracing::info!(generation, "Service-side Machine Plugin document reloaded");
                state.machine_snapshots.publish().await;
            }
            Ok(None) => {}
            Err(error) => {
                tracing::error!(%error, "rejected the Machine Plugin document");
            }
        }
        let desired = state.desired_machine_components.current();
        if desired.is_empty() {
            continue;
        }
        let frozen = state.convergence_freeze.current();
        if frozen.is_some() != was_frozen {
            was_frozen = frozen.is_some();
            match &frozen {
                Some(record) => tracing::warn!(
                    actor = %record.actor,
                    reason = record.reason.as_deref().unwrap_or("unstated"),
                    "component convergence is frozen"
                ),
                None => tracing::info!("component convergence resumed"),
            }
        }
        let machines = match machine_snapshots.load().await {
            Ok(machines) => machines,
            Err(error) => {
                tracing::warn!(%error, "loading Machines for component convergence");
                continue;
            }
        };
        for summary in machines {
            if state.component_convergence.is_in_flight(&summary.id) {
                continue;
            }
            let attempts = state.component_convergence.attempts(&summary.id);
            let plan = crate::machine_convergence::plan_machine(
                &summary,
                &desired,
                &attempts,
                frozen.is_some(),
                now_ms(),
            );
            if summary.connected {
                // A converged component keeps no history. An offline Machine
                // reports nothing, so it never prunes: reconnecting must not
                // become a way to clear a blocked digest.
                state.component_convergence.retain(
                    &summary.id,
                    &plan.reported.iter().map(|entry| entry.id.clone()).collect(),
                );
            }
            if plan.dispatch.is_empty() {
                continue;
            }
            if state
                .machine_control
                .connection_age(&summary.id)
                .is_none_or(|age| age < MACHINE_CONVERGENCE_CONNECTION_GRACE)
            {
                continue;
            }
            if !state.component_convergence.begin(&summary.id) {
                continue;
            }
            let task_state = Arc::clone(&state);
            let snapshots = machine_snapshots.clone();
            tokio::spawn(async move {
                let machine_id = summary.id;
                let request_id = machine_request_id("converge");
                let components: Vec<crate::machine_protocol::ComponentId> = plan
                    .dispatch
                    .iter()
                    .map(|component| component.id.clone())
                    .collect();
                tracing::info!(
                    %machine_id,
                    %request_id,
                    components = components.len(),
                    "converging signed Machine components"
                );
                task_state.component_convergence.record_dispatch(
                    &machine_id,
                    &plan.dispatch,
                    policy,
                    now_ms(),
                );
                let outcome = task_state
                    .machine_control
                    .command_request_with_timeout(
                        &machine_id,
                        request_id.clone(),
                        crate::machine_protocol::MachineCommand::Reconcile {
                            request_id: request_id.clone(),
                            components: plan.dispatch.clone(),
                        },
                        MACHINE_COMPONENT_COMMAND_TIMEOUT,
                    )
                    .await;
                match outcome {
                    Ok(()) => {
                        task_state.component_convergence.record_outcome(
                            &machine_id,
                            &plan.dispatch,
                            None,
                        );
                        tracing::info!(
                            %machine_id,
                            %request_id,
                            "Machine accepted the component reconcile"
                        );
                    }
                    Err(error) => {
                        task_state.component_convergence.record_outcome(
                            &machine_id,
                            &plan.dispatch,
                            Some(&error),
                        );
                        tracing::warn!(
                            %machine_id,
                            %request_id,
                            %error,
                            "Machine component convergence failed"
                        );
                    }
                }
                task_state.component_convergence.finish(&machine_id);
                snapshots.publish().await;
            });
        }
    }
}

pub async fn record_lifecycle_incidents(store: &Store, rows: &[Envelope]) -> anyhow::Result<()> {
    for envelope in rows {
        record_lifecycle_incident(store, envelope, now_ms(), true).await?;
    }
    Ok(())
}

/// The incident of one row, or the recovery that it shows. Repeating it changes
/// nothing. `occurred_at_ms` is the time of the event. Without `tell` the owner
/// is not notified of it.
pub async fn record_lifecycle_incident(
    store: &Store,
    envelope: &Envelope,
    occurred_at_ms: i64,
    tell: bool,
) -> anyhow::Result<()> {
    if let Event::TurnEnd { stop_reason, .. } = &envelope.event
        && let Some(raw_summary) = stop_reason.strip_prefix("error: ")
    {
        let classification = classify_session_error(raw_summary);
        let (summary, truncated) = bounded_incident_summary(raw_summary);
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(format!("{classification}:{raw_summary}").as_bytes())
        );
        let incident_id = format!("turn-error:{}:{}", envelope.session_id, envelope.seq);
        store
            .note_runtime_incident(&crate::store::RuntimeIncidentWrite {
                id: incident_id.clone(),
                occurred_at_ms,
                source: "controller".to_owned(),
                classification: classification.to_owned(),
                severity: session_error_severity(classification).to_owned(),
                state: "failed".to_owned(),
                summary: summary.clone(),
                fingerprint,
                session_id: Some(envelope.session_id.clone()),
                client_id: None,
                machine_id: None,
                trace_id: None,
                build: Some(env!("CARGO_PKG_VERSION").to_owned()),
                evidence_start_ms: occurred_at_ms.saturating_sub(30_000),
                evidence_end_ms: occurred_at_ms.saturating_add(30_000),
                detail: serde_json::json!({
                    "source": "turn_failure",
                    "turn_end_seq": envelope.seq,
                    "stop_reason": summary,
                    "truncated": truncated,
                }),
            })
            .await?;
        if tell {
            let one =
                crate::task_notifications::Occurrence::incident(&envelope.session_id, &incident_id);
            store.record_occurrence(&one, occurred_at_ms).await?;
        }
        tracing::error!(
            incident_id,
            session_id = %envelope.session_id,
            classification,
            error = %raw_summary,
            "agent turn failed"
        );
    }
    let Event::Lifecycle { status, detail } = &envelope.event else {
        return Ok(());
    };
    if let Some(recovery_outcome) = lifecycle_incident_recovery_outcome(*status) {
        let recovered = store
            .note_incident_recovery(&envelope.session_id, occurred_at_ms, recovery_outcome)
            .await?;
        if recovered > 0 {
            tracing::info!(
                session_id = %envelope.session_id,
                recovery_outcome,
                "runtime incident recovered"
            );
        }
        return Ok(());
    }
    if !matches!(status, Status::Crashed | Status::Interrupted) {
        return Ok(());
    }
    let classification = if *status == Status::Interrupted {
        classify_interruption_detail(detail.as_deref())
    } else {
        classify_crash_detail(detail.as_deref())
    };
    let raw_summary = detail.as_deref().unwrap_or(if *status == Status::Crashed {
        "Runtime crashed without a diagnostic detail"
    } else {
        "Runtime was interrupted"
    });
    let (summary, truncated) = bounded_incident_summary(raw_summary);
    let fingerprint = format!(
        "{:x}",
        Sha256::digest(format!("{classification}:{raw_summary}").as_bytes())
    );
    let incident_id = format!("lifecycle:{}:{}", envelope.session_id, envelope.seq);
    store
        .note_runtime_incident(&crate::store::RuntimeIncidentWrite {
            id: incident_id.clone(),
            occurred_at_ms,
            source: "controller".to_owned(),
            classification: classification.to_owned(),
            severity: if *status == Status::Crashed
                && !matches!(
                    classification,
                    "provider_refusal" | "provider_input_rejected"
                ) {
                "critical".to_owned()
            } else {
                "warning".to_owned()
            },
            state: "active".to_owned(),
            summary: summary.clone(),
            fingerprint,
            session_id: Some(envelope.session_id.clone()),
            client_id: None,
            machine_id: None,
            trace_id: None,
            build: Some(env!("CARGO_PKG_VERSION").to_owned()),
            evidence_start_ms: occurred_at_ms.saturating_sub(30_000),
            evidence_end_ms: occurred_at_ms.saturating_add(30_000),
            detail: serde_json::json!({
                "status": status,
                "lifecycle_seq": envelope.seq,
                "detail": summary,
                "truncated": truncated,
            }),
        })
        .await?;
    // A crash has nobody watching it end; an interruption is recovered.
    if tell && *status == Status::Crashed {
        let one =
            crate::task_notifications::Occurrence::incident(&envelope.session_id, &incident_id);
        store.record_occurrence(&one, occurred_at_ms).await?;
    }
    tracing::error!(
        incident_id,
        session_id = %envelope.session_id,
        classification,
        lifecycle_seq = envelope.seq,
        detail = summary,
        "runtime incident opened"
    );
    Ok(())
}

pub fn classify_crash_detail(detail: Option<&str>) -> &'static str {
    if detail == Some(crate::core::MODEL_REFUSAL_DETAIL) {
        return "provider_refusal";
    }
    // The agent refused the prompt before running it (nothing was sent):
    // refused input the owner can correct, not a runtime failure.
    if detail.is_some_and(crate::account_controls::is_prompt_rejection) {
        return "provider_input_rejected";
    }
    // A non-refusal backend step error (such as HTTP 404 or 400) terminated
    // the executor while keeping the worker alive and the account healthy.
    if detail.is_some_and(crate::account_controls::is_step_failure) {
        return "provider_step_failed";
    }
    if detail.is_some_and(crate::provider_behavior::is_session_restore_timeout_error) {
        return "session_restore_timeout";
    }
    if detail.is_some_and(is_context_window_rejection) {
        return "provider_context_limit";
    }
    if detail.is_some_and(is_empty_stream_failure) {
        return "provider_empty_stream";
    }
    let detail = detail.unwrap_or_default().to_ascii_lowercase();
    if detail.contains("worker")
        && (detail.contains("before readiness")
            || detail.contains("did not become ready")
            || detail.contains("generation launch failed")
            || detail.contains("spawning worker")
            || detail.contains("transient worker unit"))
    {
        "worker_startup_failure"
    } else if detail.contains("oom")
        || detail.contains("out of memory")
        || detail.contains("signal: 9")
    {
        "resource_exhaustion"
    } else if detail.contains("protocol") || detail.contains("frame") || detail.contains("json-rpc")
    {
        "protocol_failure"
    } else if detail.contains("connection")
        || detail.contains("disconnected")
        || detail.contains("network error")
        || detail.contains("socket")
        || detail.contains("timed out")
    {
        "transport_failure"
    } else if detail.contains("exited")
        || detail.contains("exit status")
        || detail.contains("signal")
    {
        "process_exit"
    } else {
        "runtime_failure"
    }
}

pub fn bounded_incident_summary(value: &str) -> (String, bool) {
    let mut end = value.len().min(4 * 1024);
    while !value.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    (value[..end].to_owned(), end < value.len())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NonEventWriteOutcome {
    Committed,
    /// Transient or unclassified global DB fault: retry indefinitely without dropping writes.
    RetryableFailure,
    /// Positively classified foreign-key constraint violation (`23503` / SQLite `787`).
    ForeignKeyFailure,
    /// Positively classified terminal validation/constraint violation.
    TerminalFailure,
    SessionInsertConflict,
}

fn is_session_insert_conflict(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(<dyn std::error::Error + 'static>::is::<crate::store::SessionInsertConflictError>)
}

pub async fn retry_store_write(store: &Store, write: &StoreWrite) -> bool {
    retry_store_write_classified(store, write).await == NonEventWriteOutcome::Committed
}

async fn retry_store_write_classified(store: &Store, write: &StoreWrite) -> NonEventWriteOutcome {
    let mut last_error = None;
    for attempt in 0..4 {
        match apply_store_write(store, write).await {
            Ok(()) => return NonEventWriteOutcome::Committed,
            Err(error) if is_session_insert_conflict(&error) => {
                tracing::error!(
                    %error,
                    ?write,
                    "store writer quarantining terminally conflicting session insert"
                );
                return NonEventWriteOutcome::SessionInsertConflict;
            }
            Err(error) if crate::store::is_terminal_store_write_error(&error) => {
                tracing::error!(
                    %error,
                    ?write,
                    "store writer dropping terminally invalid write"
                );
                return NonEventWriteOutcome::TerminalFailure;
            }
            Err(e) => {
                last_error = Some(e);
                tokio::time::sleep(std::time::Duration::from_millis(50 * (1 << attempt))).await;
            }
        }
    }
    let fk_violation = last_error
        .as_ref()
        .is_some_and(crate::store::is_foreign_key_violation_error);
    if let Some(error) = last_error {
        tracing::error!(%error, ?write, fk_violation, "store writer exhausted intent retries");
    }
    if fk_violation {
        NonEventWriteOutcome::ForeignKeyFailure
    } else {
        NonEventWriteOutcome::RetryableFailure
    }
}

async fn apply_non_event_write(
    store: &Store,
    write: &StoreWrite,
    acks: Option<&crate::core::StoreAckSink>,
) -> NonEventWriteOutcome {
    if let StoreWrite::UpsertWakeup { ack_id, .. } = write {
        return apply_wakeup_write(store, write, ack_id.zip(acks)).await;
    }
    if let StoreWrite::SetAgentSessionId {
        session_id,
        agent_session_id: Some(id),
    } = write
        && id.contains('\0')
    {
        tracing::warn!(
            session = %session_id,
            "discarding malformed SetAgentSessionId containing NUL byte"
        );
        return NonEventWriteOutcome::Committed;
    }
    if let StoreWrite::ReloadProviderWithRollback {
        meta,
        rollback_key,
        rollback_value,
        ack_id,
    } = write
    {
        let outcome =
            retry_reload_provider_with_rollback_write(store, meta, rollback_key, rollback_value)
                .await;
        let ok = outcome.is_ok();
        if let (Some(id), Some(acks)) = (ack_id, acks) {
            acks.complete(*id, outcome);
        }
        return if ok {
            NonEventWriteOutcome::Committed
        } else {
            NonEventWriteOutcome::RetryableFailure
        };
    }
    if let StoreWrite::MarkReloadStopAttempted {
        session_id,
        rollback_key,
        expected_operation_id,
        expected_target_version,
        expected_target_digest,
        rollback_value,
        ack_id,
    } = write
    {
        let outcome = retry_mark_reload_stop_attempted_write(
            store,
            session_id,
            rollback_key,
            expected_operation_id,
            expected_target_version,
            expected_target_digest,
            rollback_value,
        )
        .await;
        let ok = outcome.is_ok();
        if let (Some(id), Some(acks)) = (ack_id, acks) {
            acks.complete(*id, outcome);
        }
        return if ok {
            NonEventWriteOutcome::Committed
        } else {
            NonEventWriteOutcome::RetryableFailure
        };
    }
    if let StoreWrite::RollbackProvider {
        meta,
        expected_target_version,
        expected_target_digest,
        ack_id,
    } = write
    {
        let outcome = retry_rollback_provider_write(
            store,
            meta,
            expected_target_version,
            expected_target_digest,
        )
        .await;
        let ok = outcome.is_ok();
        if let (Some(id), Some(acks)) = (ack_id, acks) {
            acks.complete(*id, outcome);
        }
        return if ok {
            NonEventWriteOutcome::Committed
        } else {
            NonEventWriteOutcome::RetryableFailure
        };
    }
    if let StoreWrite::UpdatePending {
        session_id,
        queue,
        drafts,
        released_claims,
        require_claim_release: true,
        ack_id,
        ..
    } = write
    {
        let outcome =
            retry_conditional_pending_write(store, session_id, queue, drafts, released_claims)
                .await;
        let ok = outcome.is_ok();
        if let (Some(id), Some(acks)) = (ack_id, acks) {
            acks.complete(*id, outcome);
        }
        return if ok {
            NonEventWriteOutcome::Committed
        } else {
            NonEventWriteOutcome::RetryableFailure
        };
    }
    if let StoreWrite::UpdatePendingInFlight {
        session_id,
        queue,
        drafts,
        op,
        ack_id,
    } = write
    {
        return apply_update_pending_in_flight(store, acks, session_id, queue, drafts, op, *ack_id)
            .await;
    }
    let outcome = retry_store_write_classified(store, write).await;
    let succeeded = outcome == NonEventWriteOutcome::Committed;
    if let StoreWrite::UpdatePending {
        ticket: Some(ticket),
        ..
    } = write
    {
        match outcome {
            NonEventWriteOutcome::Committed => ticket.stored(),
            NonEventWriteOutcome::RetryableFailure => ticket.unclear(),
            _ => {}
        }
    }
    if let StoreWrite::UpdatePending {
        ack_id: Some(id), ..
    } = write
        && let Some(acks) = acks
    {
        acks.complete(
            *id,
            if succeeded {
                Ok(true)
            } else {
                Err("durable pending queue write failed".to_owned())
            },
        );
    }
    outcome
}

async fn apply_wakeup_write(
    store: &Store,
    write: &StoreWrite,
    ack: Option<(u64, &crate::core::StoreAckSink)>,
) -> NonEventWriteOutcome {
    match wakeup_writes::apply(store, write, ack).await {
        Ok(()) => NonEventWriteOutcome::Committed,
        Err(wakeup_writes::Failure::Terminal) => NonEventWriteOutcome::TerminalFailure,
        Err(wakeup_writes::Failure::ForeignKey) => NonEventWriteOutcome::ForeignKeyFailure,
        Err(wakeup_writes::Failure::Retryable) => NonEventWriteOutcome::RetryableFailure,
    }
}

async fn retry_conditional_pending_write(
    store: &Store,
    session_id: &str,
    queue: &[crate::core::QueuedMessage],
    drafts: &[crate::core::QueuedMessage],
    released_claims: &[crate::store::NoticeClaimRelease],
) -> Result<bool, String> {
    let mut last_error = None;
    for attempt in 0..4 {
        match store
            .update_pending_requiring_claim_release(session_id, queue, drafts, released_claims)
            .await
        {
            Ok(true) => return Ok(true),
            Ok(false) => {
                // If an earlier attempt of THIS write failed after PostgreSQL
                // committed (lost commit response), the row already carries our
                // `receipt_key` in `enqueued` with no claim stamp. Read back
                // that receipt, keeping DB lookup failures retryable (Finding 7).
                if attempt > 0 {
                    match conditional_requeue_already_committed(store, session_id, released_claims)
                        .await
                    {
                        Ok(true) => return Ok(true),
                        Ok(false) => return Ok(false),
                        Err(e) => {
                            last_error = Some(e);
                            tokio::time::sleep(std::time::Duration::from_millis(
                                50 * (1 << attempt),
                            ))
                            .await;
                            continue;
                        }
                    }
                }
                return Ok(false);
            }
            Err(e) => {
                last_error = Some(e);
                tokio::time::sleep(std::time::Duration::from_millis(50 * (1 << attempt))).await;
            }
        }
    }
    let error = last_error
        .map(|e| e.to_string())
        .unwrap_or_else(|| "durable pending queue write failed".to_owned());
    tracing::error!(%error, session_id, "conditional pending write exhausted retries");
    Err(error)
}

async fn conditional_requeue_already_committed(
    store: &Store,
    session_id: &str,
    released_claims: &[crate::store::NoticeClaimRelease],
) -> anyhow::Result<bool> {
    for release in released_claims {
        if let Some(delivery) = store
            .call_notice_by_parent_completion_id(session_id, &release.completion_id)
            .await?
            && delivery.last_undelivered_key.as_deref() == Some(release.receipt_key.as_str())
            && delivery.state == crate::store::NoticeDeliveryState::Enqueued
            && delivery.dispatch_started_at_ms.is_none()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn apply_provider_reload_write(store: &Store, write: &StoreWrite) -> anyhow::Result<()> {
    match write {
        StoreWrite::ReloadProvider(meta) => store.reload_provider(meta).await,
        StoreWrite::ReloadProviderWithRollback {
            meta,
            rollback_key,
            rollback_value,
            ..
        } => {
            let applied = store
                .reload_provider_with_rollback(meta, Some((rollback_key, rollback_value)))
                .await?;
            anyhow::ensure!(
                applied,
                "session {} login changed; Provider release not persisted",
                meta.id
            );
            Ok(())
        }
        StoreWrite::MarkReloadStopAttempted {
            session_id,
            rollback_key,
            expected_operation_id,
            expected_target_version,
            expected_target_digest,
            rollback_value,
            ..
        } => store
            .mark_reload_stop_attempted(
                session_id,
                rollback_key,
                expected_operation_id,
                expected_target_version,
                expected_target_digest,
                rollback_value,
            )
            .await
            .map(|_| ()),
        StoreWrite::RollbackProvider {
            meta,
            expected_target_version,
            expected_target_digest,
            ..
        } => store
            .rollback_provider_reload(meta, expected_target_version, expected_target_digest)
            .await
            .map(|_| ()),
        _ => Ok(()),
    }
}

pub async fn apply_store_write(store: &Store, write: &StoreWrite) -> anyhow::Result<()> {
    match write {
        StoreWrite::InsertSession(meta) => store.insert_session(meta).await,
        StoreWrite::AppendEvent(_) | StoreWrite::Moved { .. } => Ok(()),
        StoreWrite::UpdateStatus { session_id, status } => {
            store.update_status(session_id, *status).await
        }
        StoreWrite::RecordSessionError {
            id,
            session_id,
            occurred_at_ms,
            message,
        } => {
            let classification = classify_session_error(message);
            let fingerprint = format!(
                "{:x}",
                Sha256::digest(format!("{classification}:{message}").as_bytes())
            );
            store
                .note_runtime_incident(&crate::store::RuntimeIncidentWrite {
                    id: id.clone(),
                    occurred_at_ms: *occurred_at_ms,
                    source: "controller".to_owned(),
                    classification: classification.to_owned(),
                    severity: session_error_severity(classification).to_owned(),
                    state: "failed".to_owned(),
                    summary: message.clone(),
                    fingerprint,
                    session_id: Some(session_id.clone()),
                    client_id: None,
                    machine_id: None,
                    trace_id: None,
                    build: Some(env!("CARGO_PKG_VERSION").to_owned()),
                    evidence_start_ms: occurred_at_ms.saturating_sub(30_000),
                    evidence_end_ms: occurred_at_ms.saturating_add(30_000),
                    detail: serde_json::json!({ "source": "session_error" }),
                })
                .await?;
            store
                .record_occurrence(
                    &crate::task_notifications::Occurrence::incident(session_id, id),
                    now_ms(),
                )
                .await
        }
        StoreWrite::RecordTurnCompletion(row) => store.upsert_turn_completion(row).await,
        StoreWrite::RecordOccurrence(occurrence) => {
            store.record_occurrence(occurrence, now_ms()).await
        }
        StoreWrite::UpdateTitle { session_id, title } => {
            store.update_title(session_id, title).await
        }
        StoreWrite::UpdateCwd {
            session_id,
            cwd,
            title,
        } => store.update_cwd(session_id, cwd, title.as_deref()).await,
        StoreWrite::ReloadProvider(_)
        | StoreWrite::ReloadProviderWithRollback { .. }
        | StoreWrite::MarkReloadStopAttempted { .. }
        | StoreWrite::RollbackProvider { .. } => apply_provider_reload_write(store, write).await,
        StoreWrite::SetAgentSessionId {
            session_id,
            agent_session_id,
        } => {
            store
                .update_agent_session_id(session_id, agent_session_id.as_deref())
                .await
        }
        StoreWrite::ClearAgentSession { .. } | StoreWrite::ClearEvents { .. } => {
            clear_context(store, write).await.map(|_| ())
        }
        StoreWrite::UpdateConfigOptions {
            session_id,
            options,
        } => store.update_config_options(session_id, options).await,
        StoreWrite::UpdateSessionUsage { session_id, usage } => {
            store.update_session_usage(session_id, usage.as_ref()).await
        }
        StoreWrite::UpdateConfigPreferences {
            session_id,
            preferences,
        } => {
            store
                .update_config_preferences(session_id, preferences)
                .await
        }
        StoreWrite::DeleteSession(id) => store.delete_session(id).await,
        StoreWrite::UpdatePending {
            session_id,
            queue,
            drafts,
            settled_notices,
            released_claims,
            retired_dispatches,
            consumed_wakeup,
            ..
        } => {
            let there = store
                .update_pending_consuming_wakeup(
                    session_id,
                    queue,
                    drafts,
                    settled_notices,
                    released_claims,
                    retired_dispatches,
                    *consumed_wakeup,
                )
                .await?;
            if !there {
                in_flight_writes::refuse_queue_save(write, "its session is not in the Store");
            }
            Ok(())
        }
        StoreWrite::UpdatePendingInFlight { .. } | StoreWrite::MutateInFlightPrompts { .. } => {
            apply_in_flight_store_write(store, write).await
        }
        StoreWrite::UpdateSessionOrder { order } => store.update_session_order(order).await,
        StoreWrite::UpdateWorkspaceOrder { owner, order } => {
            store.update_workspace_order(owner, order).await
        }
        StoreWrite::ReplaceSessionFolders {
            owner_user_id,
            folders,
        } => super::pinned_docs::folders::replace(store, owner_user_id.as_deref(), folders).await,
        StoreWrite::UpdateSessionPlacement { placements } => {
            store.update_session_placement(placements).await
        }
        StoreWrite::SetSessionsTrashed {
            session_ids,
            trashed_at_ms,
            cascade,
        } => {
            store
                .set_sessions_trashed_with_cascade(session_ids, *trashed_at_ms, cascade)
                .await
        }
        StoreWrite::UpdateMobileReviewState { session_id, value } => {
            store.update_mobile_review_state(session_id, value).await
        }
        StoreWrite::UpsertWakeup {
            session_id,
            fire_at_ms,
            prompt,
            ..
        } => store
            .upsert_wakeup(session_id, *fire_at_ms, prompt)
            .await
            .map(drop),
        StoreWrite::DeleteWakeup { session_id } => store.delete_wakeup(session_id).await,
        StoreWrite::PutSetting { key, value } => store.put_setting(key, value).await,
        StoreWrite::FreezeLineagePrefix { .. } | StoreWrite::Barrier { .. } => Ok(()),
    }
}

/// Clear conversation and context resets: each is one store transaction with
/// the restart fence of the native ids it discards.
async fn clear_context(
    store: &Store,
    write: &StoreWrite,
) -> anyhow::Result<Option<serde_json::Value>> {
    match write {
        StoreWrite::ClearAgentSession {
            session_id,
            fence_key,
            fence,
        } => store
            .clear_agent_session_id(session_id, fence_key, fence)
            .await
            .map(|_| None),
        StoreWrite::ClearEvents {
            session_id,
            calls_before_ms,
            fence,
            turn_lost,
            cleared_worker,
            ..
        } => {
            fn setting(
                entry: &Option<(String, serde_json::Value)>,
            ) -> Option<(&str, &serde_json::Value)> {
                entry.as_ref().map(|(key, value)| (key.as_str(), value))
            }
            store
                .clear_conversation(
                    session_id,
                    *calls_before_ms,
                    setting(fence),
                    setting(turn_lost),
                    setting(cleared_worker),
                )
                .await
        }
        _ => anyhow::bail!("not a Clear store write"),
    }
}

/// Run a retention pass every `plugins.generation_retention_interval`, and an
/// extra pass for one Device as soon as its available disk falls below the
/// watermark it declared, at most once per `plugins.urgent_retention_cooldown`.
/// Both settings are re-read live.
pub async fn run_generation_retention(state: Arc<AppState>) {
    tokio::time::sleep(GENERATION_RETENTION_DELAY).await;
    let mut last_pass: Option<tokio::time::Instant> = None;
    let mut urgent_passes: HashMap<String, tokio::time::Instant> = HashMap::new();
    loop {
        let interval = state
            .service_config
            .get(&crate::config::schema::PLUGIN_GENERATION_RETENTION_INTERVAL);
        if last_pass.is_none_or(|at| at.elapsed() >= interval) {
            last_pass = Some(tokio::time::Instant::now());
            // Re-pin long-dormant sessions first so this pass can retire the
            // generations they no longer hold.
            dormant_pins::repin(&state).await;
            generation_retention_pass(&state, None).await;
            catalog_retention_pass(&state).await;
            adopt_shared_provider_authentication(&state).await;
        } else {
            let cooldown = state
                .service_config
                .get(&crate::config::schema::PLUGIN_URGENT_RETENTION_COOLDOWN);
            for (machine, observed) in state.machine_control.below_disk_watermark() {
                if urgent_passes
                    .get(&machine)
                    .is_some_and(|at| at.elapsed() < cooldown)
                {
                    continue;
                }
                tracing::warn!(
                    %machine,
                    disk_available_bytes = observed.resources.disk_available_bytes,
                    disk_low_watermark_bytes = ?observed.resources.disk_low_watermark_bytes,
                    "Device disk is below its low watermark; retiring Plugin generations now"
                );
                urgent_passes.insert(machine.clone(), tokio::time::Instant::now());
                generation_retention_pass(&state, Some(&machine)).await;
            }
        }
        tokio::time::sleep(URGENT_RETENTION_POLL).await;
    }
}

/// Ask each connected Machine (or only `only`) to retire Agent Provider
/// generations no recoverable session pins. The Machine keeps the active and
/// rollback generations itself and refuses while an installation is
/// unreconciled; the same request also prunes its unreferenced artifact cache.
/// Ask one Machine to retire generations left by Plugins it no longer has
/// installed, keeping those still pinned and any saga that may compensate.
pub async fn retire_uninstalled_generations(
    state: &AppState,
    machine_id: &str,
    referenced: &HashMap<(String, String), BTreeSet<String>>,
    unfinished: &[(String, String)],
) {
    let request = crate::generation_retention::UninstalledRequest {
        referenced: referenced
            .iter()
            .filter(|((machine, _), _)| machine == machine_id)
            .map(|((_, plugin), digests)| (plugin.clone(), digests.clone()))
            .collect(),
        skip: unfinished
            .iter()
            .filter(|(machine, _)| machine == machine_id)
            .map(|(_, plugin)| plugin.clone())
            .collect(),
    };
    if !request.is_valid() {
        tracing::warn!(machine = %machine_id, "skipping invalid uninstalled generation retention request");
        return;
    }
    let Ok(payload) = serde_json::to_value(&request) else {
        return;
    };
    match state
        .machine_control
        .adapter_request(
            machine_id,
            crate::generation_retention::UNINSTALLED_ADAPTER,
            payload,
        )
        .await
        .and_then(|value| {
            serde_json::from_value::<Vec<crate::generation_retention::Outcome>>(value)
                .map_err(|error| error.to_string())
        }) {
        Ok(outcomes) => {
            for outcome in outcomes {
                tracing::info!(
                    machine = %machine_id,
                    plugin = %outcome.plugin_id,
                    retired = ?outcome.retired,
                    freed_bytes = outcome.freed_bytes,
                    "retired uninstalled Plugin generations"
                );
            }
        }
        // Machines released before this adapter refuse it; that is expected
        // until they upgrade, so it is not a warning.
        Err(error) => tracing::debug!(
            machine = %machine_id,
            %error,
            "uninstalled Plugin generation retention unavailable"
        ),
    }
}

/// Retire Service Catalog releases nothing resolves any more; the keep set is
/// every identity a session, a Device or an install operation still names.
pub async fn catalog_retention_pass(state: &AppState) {
    let keep_releases = state
        .service_config
        .get(&crate::config::schema::PLUGIN_CATALOG_KEEP_RELEASES);
    if keep_releases <= 0 {
        return;
    }
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let mut keep = crate::plugin_catalog::CatalogKeepSet::default();
    for session in state.hub.session_list() {
        keep.insert(&session.provider_generation_digest);
    }
    match store.deleted_session_generations().await {
        Ok(deleted) => {
            for (_, _, digest) in deleted {
                keep.insert(&digest);
            }
        }
        Err(error) => {
            tracing::warn!(%error, "skipping Plugin Catalog retention");
            return;
        }
    }
    match store.plugin_install_generation_digests().await {
        Ok(digests) => {
            for digest in digests {
                keep.insert(&digest);
            }
        }
        Err(error) => {
            tracing::warn!(%error, "skipping Plugin Catalog retention");
            return;
        }
    }
    // Named logins are verified against their signed-in release when a
    // compatible later release uses them; never retire that manifest.
    match store.native_login_generation_digests().await {
        Ok(digests) => {
            for digest in digests {
                keep.insert(&digest);
            }
        }
        Err(error) => {
            tracing::warn!(%error, "skipping Plugin Catalog retention");
            return;
        }
    }
    let Ok(machines) = state.machine_snapshots.load().await else {
        return;
    };
    for machine in &machines {
        for plugin in &machine.plugins {
            keep.insert(&plugin.generation_digest);
            if let Some(digest) = &plugin.rollback_generation_digest {
                keep.insert(digest);
            }
        }
    }
    let referenced = keep.len();
    match state
        .plugin_catalog
        .retire_unreferenced(keep, keep_releases)
        .await
    {
        Ok(outcome) if outcome.retired.is_empty() && outcome.artifact_directories_removed == 0 => {}
        Ok(outcome) => {
            tracing::info!(
                retired = ?outcome.retired,
                retained = outcome.retained,
                referenced,
                artifact_directories_removed = outcome.artifact_directories_removed,
                freed_bytes = outcome.freed_bytes,
                "retired unreferenced Plugin Catalog releases"
            );
            if let Err(error) = state
                .plugin_catalog
                .refresh_with_runtime(&state.plugin_storage)
                .await
            {
                tracing::warn!(%error, "Plugin Catalog refresh after retention failed");
            } else if let Err(error) = state.provider_catalog.refresh_external() {
                tracing::warn!(%error, "Provider Catalog refresh after retention failed");
            }
        }
        Err(error) => tracing::warn!(%error, "Plugin Catalog retention failed"),
    }
}

async fn retire_plugin_generation(
    state: &AppState,
    machine_id: &str,
    plugin_id: String,
    plugin_kind: cowboy_plugin_sdk::PluginKind,
    referenced: BTreeSet<String>,
) {
    let request = crate::generation_retention::Request {
        referenced,
        plugin_id,
    };
    if !request.is_valid() {
        tracing::warn!(machine = %machine_id, plugin = %request.plugin_id, "skipping invalid generation retention request");
        return;
    }
    let plugin_id = request.plugin_id.clone();
    let Ok(payload) = serde_json::to_value(&request) else {
        return;
    };
    match state
        .machine_control
        .adapter_request(machine_id, crate::generation_retention::ADAPTER, payload)
        .await
        .and_then(|value| {
            serde_json::from_value::<crate::generation_retention::Outcome>(value)
                .map_err(|error| error.to_string())
        }) {
        Ok(outcome) if !outcome.retired.is_empty() => tracing::info!(
            machine = %machine_id,
            plugin = %plugin_id,
            retired = ?outcome.retired,
            freed_bytes = outcome.freed_bytes,
            "retired unreferenced Plugin generations"
        ),
        Ok(_) => {}
        Err(error)
            if plugin_kind != cowboy_plugin_sdk::PluginKind::AgentProvider
                && error.contains(
                    "only Agent Provider and Machine browser generations are retired",
                ) =>
        {
            tracing::debug!(
                machine = %machine_id,
                plugin = %plugin_id,
                "older Machine predates non-Agent Plugin generation retention"
            );
        }
        Err(error) => tracing::warn!(
            machine = %machine_id,
            plugin = %plugin_id,
            %error,
            "Plugin generation retention failed"
        ),
    }
}

pub async fn generation_retention_pass(state: &AppState, only: Option<&str>) {
    let Ok(machines) = state.machine_snapshots.load().await else {
        return;
    };
    let mut referenced = referenced_generations(&state.hub.session_list());
    // Soft-deleted sessions stay recoverable until purged. Without that
    // list a pass could retire their generations, so skip it entirely.
    let Some(store) = state.store.as_ref() else {
        return;
    };
    match store.deleted_session_generations().await {
        Ok(deleted) => {
            for (machine_id, provider, digest) in deleted {
                referenced
                    .entry((machine_id, provider))
                    .or_default()
                    .insert(digest);
            }
        }
        Err(error) => {
            tracing::warn!(%error, "skipping Plugin generation retention");
            return;
        }
    }
    // A worker the Machine reports can still run a generation its session
    // record no longer pins: a cutover relaunched it on its declared
    // generation, or a surviving worker is reconciled only on reconnect.
    // Keep what every observed worker was launched with.
    for machine in &machines {
        if let Some(runtime) = state.runtime_router.runtime(&machine.id) {
            for (provider, digest) in runtime.worker_provider_generations() {
                referenced
                    .entry((machine.id.clone(), provider))
                    .or_default()
                    .insert(digest);
            }
        }
    }
    let auth_referenced = auth_retention::snapshot(state, store, &machines).await;
    // An unreadable uninstall ledger only skips uninstalled-Plugin cleanup.
    let unfinished_uninstalls = match store.unfinished_plugin_uninstalls().await {
        Ok(pairs) => Some(pairs),
        Err(error) => {
            tracing::warn!(%error, "skipping uninstalled Plugin generation retention");
            None
        }
    };
    for machine in machines {
        if only.is_some_and(|id| id != machine.id) {
            continue;
        }
        if !machine.connected || !machine.capabilities.hibernation {
            // Machines older than protocol 26 lack the retention adapter.
            continue;
        }
        let retainable: Vec<(String, cowboy_plugin_sdk::PluginKind)> = machine
            .plugins
            .iter()
            .filter(|plugin| {
                matches!(
                    plugin.plugin_kind,
                    cowboy_plugin_sdk::PluginKind::AgentProvider
                        | cowboy_plugin_sdk::PluginKind::CodeIntelligence
                        | cowboy_plugin_sdk::PluginKind::MemoryBackend
                        | cowboy_plugin_sdk::PluginKind::CallProfile
                ) && plugin.state == crate::machine_protocol::PluginInstallationState::Active
            })
            .map(|plugin| (plugin.plugin_id.clone(), plugin.plugin_kind))
            .collect();
        // Retire superseded native profiles before Plugin generations so
        // their old executable pins can be released in the same pass.
        if let Some(auth_referenced) = &auth_referenced {
            auth_retention::retire_named(state, &machine, &auth_referenced.named).await;
            retire_auth_generations(state, &machine, &auth_referenced.default).await;
        }
        for (plugin_id, plugin_kind) in retainable {
            // Forward all known session pins for (machine, plugin_id) even if
            // the slot was reinstalled under a non-Agent kind, so soft-deleted
            // sessions pinning historical generations are never dropped.
            let pinned = referenced
                .get(&(machine.id.clone(), plugin_id.clone()))
                .cloned()
                .unwrap_or_default();
            retire_plugin_generation(state, &machine.id, plugin_id, plugin_kind, pinned).await;
        }
        if let Some(unfinished) = &unfinished_uninstalls {
            retire_uninstalled_generations(state, &machine.id, &referenced, unfinished).await;
        }
    }
}

pub fn recoverable_provider_auth_failure(
    hub: &Hub,
    session_id: &str,
) -> Option<((Status, u64), String)> {
    // A trashed session refuses every reload, so recovering it would only
    // reopen the same incident on each Provider status refresh. Restoring it
    // makes it eligible again.
    if hub.session_is_trashed(session_id) {
        return None;
    }
    let revision @ (status, _) = hub.status_revision(session_id)?;
    if !matches!(status, Status::Crashed | Status::Running) {
        return None;
    }
    let detail = hub.unresolved_crash_detail(session_id)?;
    crate::provider_behavior::is_provider_auth_required_error(&detail).then_some((revision, detail))
}

async fn admit_provider_auth_recovery(hub: &Hub, id: &str) -> Option<((Status, u64), String)> {
    if hub.session_is_trashed(id) {
        return None;
    }
    if hub.cold_awaits_provider_recovery(id)
        && !matches!(
            hub.ensure_resident(id, "provider_auth_recovery").await,
            Ok(true)
        )
    {
        tracing::warn!(session = %id, "Provider recovery tail unavailable; retry on next reconciliation");
        return None;
    }
    recoverable_provider_auth_failure(hub, id)
}

pub async fn recover_failed_provider_sessions(
    state: &AppState,
    statuses: &[crate::provider_service::ProviderAuthenticationStatus],
    replicas: &BTreeMap<String, ProviderDistributionOutcome>,
) -> Vec<String> {
    let mut recovered = Vec::new();
    for session in state.hub.session_list() {
        if !matches!(session.status, Status::Crashed | Status::Running)
            || session.trashed_at_ms.is_some()
            || (!state.hub.cold_awaits_provider_recovery(&session.id)
                && recoverable_provider_auth_failure(&state.hub, &session.id).is_none())
        {
            continue;
        }
        let Some(status) = statuses.iter().find(|status| {
            status.provider_id == session.provider
                && status.account_id == session.provider_account_id
        }) else {
            continue;
        };
        let Some(outcome) = replicas.get(&session.provider) else {
            continue;
        };
        let Some(package) = state.provider_catalog.package(
            &session.provider,
            &session.provider_version,
            &session.provider_generation_digest,
        ) else {
            continue;
        };
        let Ok(fingerprint) = crate::provider_account::portable_contract::fingerprint(&package)
        else {
            continue;
        };
        let Some((expected_generation, next_generation)) = provider_auth_recovery_generations(
            &session,
            status,
            &outcome.synchronized_generations,
            &fingerprint,
        ) else {
            continue;
        };
        let Some((status_revision, crash_detail)) =
            admit_provider_auth_recovery(&state.hub, &session.id).await
        else {
            continue;
        };
        let scope = if session.provider_account_id.is_default() {
            Some(Arc::clone(&state.provider_auth))
        } else {
            state
                .provider_auth
                .existing_account(&session.provider_account_id)
        };
        if !scope
            .and_then(|scope| scope.status(&session.provider))
            .is_some_and(|current| {
                current.auth_generation == next_generation
                    && current.authentication_state
                        == crate::provider_service::ServiceAuthenticationState::Ready
            })
        {
            continue;
        }
        match state.hub.begin_provider_auth_recovery(
            &session.id,
            status_revision,
            &crash_detail,
            expected_generation,
            next_generation,
        ) {
            Ok(true) => {
                if let Err(error) = state.supervisor.reload_session(&session.id, false) {
                    tracing::warn!(
                        session = %session.id,
                        provider = %session.provider,
                        %error,
                        "reloading session after Provider reauthorization"
                    );
                    state
                        .hub
                        .set_status(&session.id, Status::Crashed, Some(crash_detail.clone()));
                }
                recovered.push(session.id);
            }
            Ok(false) => {}
            Err(error) => tracing::warn!(
                session = %session.id,
                provider = %session.provider,
                %error,
                "reserving refreshed Provider authentication recovery"
            ),
        }
    }
    if !recovered.is_empty() {
        tracing::info!(sessions = ?recovered, "recovered failed sessions with refreshed Provider authentication");
    }
    recovered
}

pub fn is_context_window_rejection(detail: &str) -> bool {
    let detail = detail.to_ascii_lowercase();
    detail.contains("maximum context length")
        || detail.contains("prompt is too long")
        || (detail.contains("context window")
            && (detail.contains("exceed")
                || detail.contains("full")
                || detail.contains("limit reached")))
}

pub fn is_empty_stream_failure(detail: &str) -> bool {
    detail
        .to_ascii_lowercase()
        .contains("stream ended without receiving any events")
}

pub fn classify_session_error(detail: &str) -> &'static str {
    match classify_crash_detail(Some(detail)) {
        "runtime_failure" => "session_command_error",
        classification => classification,
    }
}

pub fn session_error_severity(classification: &str) -> &'static str {
    match classification {
        "worker_startup_failure" | "process_exit" | "resource_exhaustion" | "runtime_failure" => {
            "critical"
        }
        "provider_input_rejected" => "warning",
        _ => "error",
    }
}

pub fn classify_interruption_detail(detail: Option<&str>) -> &'static str {
    let detail = detail.unwrap_or_default().to_ascii_lowercase();
    if detail.contains("deploy")
        || detail.contains("shutdown")
        || detail.contains("controller restart")
    {
        "expected_interruption"
    } else {
        "runtime_interruption"
    }
}

#[cfg(test)]
pub(crate) use dispatch::record_dispatch_provenance_in;

#[cfg(test)]
mod provider_residency_tests {
    use super::*;

    #[tokio::test]
    async fn provider_recovery_passes_settle_ready_failure_once_per_generation() {
        let health = Arc::new(crate::core::PersistenceHealth::default());
        let (sink, rx) = crate::core::StoreSink::channel(128, health.clone());
        let fixture = crate::server::peer_notices::tests::document_fixture_with_hub(
            Hub::with_store(Some(sink)),
        )
        .await;
        let state = &fixture.state;
        let mut source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../../../../plugins/grok/provider.json")).unwrap();
        source.id = "portable-fixture".into();
        source
            .authentication
            .methods
            .retain(|method| method.native_identity.is_none());
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let (version, digest) = state
            .provider_catalog
            .install_fixture_package(package.clone());
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "xai-account".into(),
            values: BTreeMap::from([("auth_json".into(), "e30=".into())]),
        };
        let ready = state
            .provider_auth
            .commit(&package, &bundle, None, None)
            .unwrap();
        let id = "provider-recovery-settled";
        state.hub.create_session(crate::core::SessionRegistration {
            id: id.into(),
            provider: package.manifest.id.clone(),
            provider_account_id: Default::default(),
            provider_version: version,
            provider_generation_digest: digest,
            provider_auth_generation: Some(0),
            provider_behavior: Some(crate::provider_behavior::legacy_behavior(
                &package.manifest.id,
            )),
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: fixture._root.path().display().to_string(),
            title: "fixture".into(),
            origin: crate::core::SessionOrigin::Api,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        let store = state.store.as_ref().unwrap();
        store
            .insert_session(&state.hub.session_info(id).unwrap().meta)
            .await
            .unwrap();
        let (shutdown_tx, shutdown) = tokio::sync::watch::channel(false);
        let writer = tokio::spawn(run_store_writer_with_acks(
            store.clone(),
            rx,
            health,
            shutdown,
            Some(state.hub.store_ack_sink()),
        ));
        let runtime = crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![]);
        runtime.connect_for_test();
        state.runtime_router.install("hawk".into(), runtime.clone());
        state.hub.set_status(
            id,
            Status::Crashed,
            Some(crate::provider::provider_auth_required_detail(
                &package.manifest.id,
                true,
            )),
        );
        let replicas = BTreeMap::from([(
            package.manifest.id.clone(),
            ProviderDistributionOutcome {
                synchronized_generations: BTreeMap::from([("hawk".into(), ready.auth_generation)]),
                ..Default::default()
            },
        )]);
        let statuses = [ready];
        assert_eq!(
            recover_failed_provider_sessions(state, &statuses, &replicas).await,
            vec![id.to_owned()]
        );
        assert_eq!(state.hub.status(id), Some(Status::Starting));
        // This is the same lifecycle transition emitted by a replacement
        // worker's Ready frame. The native-home generation remains pinned.
        state.hub.set_status(id, Status::Running, None);
        let revision = state.hub.status_revision(id);
        let commands = runtime.pending_for_test().len();
        assert_eq!(
            state
                .hub
                .session_info(id)
                .unwrap()
                .meta
                .provider_auth_generation,
            Some(0)
        );
        for _ in 0..3 {
            assert!(
                recover_failed_provider_sessions(state, &statuses, &replicas)
                    .await
                    .is_empty()
            );
            assert_eq!(state.hub.status_revision(id), revision);
            assert_eq!(runtime.pending_for_test().len(), commands);
        }
        let receipt_key = format!(
            "{}{id}",
            crate::core::settings_keys::SESSION_PROVIDER_AUTH_RECOVERY_PREFIX
        );
        assert!(state.hub.setting(&receipt_key).is_some());
        assert!(matches!(
            state.hub.store_barrier().unwrap().await,
            Ok(Ok(true))
        ));
        assert_eq!(
            store.get_setting(&receipt_key).await.unwrap(),
            state.hub.setting(&receipt_key)
        );
        shutdown_tx.send(true).unwrap();
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn restored_provider_auth_failure_retries_unavailable_cold_tail() {
        let root = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let id = "cold-auth";
        let mut meta = crate::store::fixtures::session(id);
        meta.status = Status::Crashed;
        meta.trashed_at_ms = Some(1);
        store.insert_session(&meta).await.unwrap();
        let detail = crate::provider::provider_auth_required_detail("claude-code", true);
        let event = crate::core::Envelope {
            session_id: id.into(),
            seq: 0,
            cmid: None,
            event: crate::core::Event::Lifecycle {
                status: Status::Crashed,
                detail: Some(detail.clone()),
            },
        };
        store
            .upsert_event_batch(&[event], &std::collections::HashMap::from([(id.into(), 1)]))
            .await
            .unwrap();
        let hub = Hub::new();
        hub.restore_reconciling_runtime_with_cold_tails(
            vec![crate::core::RestoredSession {
                meta,
                log: vec![],
                event_count: 1,
                reached_start: true,
                next_seq: 1,
                queue: vec![],
                drafts: vec![],
                config_options: None,
                config_preferences: serde_json::json!({}),
                mobile_review_state: serde_json::Value::Null,
                folder_id: None,
                last_event_at_ms: None,
            }],
            &std::collections::HashMap::from([(
                id.into(),
                crate::core::ColdRestoreProjection {
                    awaiting_provider_recovery: true,
                    ..Default::default()
                },
            )]),
        );
        assert!(admit_provider_auth_recovery(&hub, id).await.is_none());
        hub.restore_items(
            &crate::session_folders::FolderActor::local(),
            &[],
            &[id.into()],
        )
        .unwrap();
        assert!(admit_provider_auth_recovery(&hub, id).await.is_none());
        assert!(hub.cold_awaits_provider_recovery(id));
        hub.set_residency_store(store);
        let (_, recovered_detail) = admit_provider_auth_recovery(&hub, id).await.unwrap();
        assert_eq!(recovered_detail, detail);
    }
}

#[cfg(test)]
#[tokio::test]
async fn catalog_retention_keeps_retired_agent_digests() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let mut meta = crate::store::fixtures::session("retired");
    meta.provider_generation_digest = "a".repeat(64);
    store.insert_session(&meta).await.unwrap();
    crate::store::fixtures::advance_agent(&store, "retired", 2, "claude-code", "default", None)
        .await;
    let mut keep = crate::plugin_catalog::CatalogKeepSet::default();
    for (_, _, digest) in store.deleted_session_generations().await.unwrap() {
        keep.insert(&digest);
    }
    assert_eq!(keep.len(), 1);
}
