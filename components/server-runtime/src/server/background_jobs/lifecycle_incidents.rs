//! The incidents that rows of a transcript report: failed turns, crashes and
//! interruptions, and that a session works again.

use super::*;
use crate::store::RuntimeIncidentWrite;
use crate::store::runtime_incidents::{IncidentChange, RowIncident};
use crate::task_notifications::Occurrence;
use crate::transcript::record::Commit;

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
    let Some(incident) = incident_of(envelope, occurred_at_ms) else {
        return Ok(());
    };
    match &incident.change {
        IncidentChange::Opened(write) => {
            store.note_runtime_incident(write).await?;
            announce(store, envelope, write, tell).await
        }
        IncidentChange::Recovered { at_ms, outcome } => {
            let id = &incident.session_id;
            let recovered = store
                .note_incident_recovery(id, incident.seq, *at_ms, outcome)
                .await?;
            if recovered > 0 {
                tracing::info!(
                    session_id = %id,
                    recovery_outcome = outcome,
                    "runtime incident recovered"
                );
            }
            Ok(())
        }
    }
}

/// The rest of `record_lifecycle_incident` for a row that was stored together
/// with its incident.
pub async fn announce_lifecycle_incident(
    store: &Store,
    envelope: &Envelope,
    occurred_at_ms: i64,
    tell: bool,
) -> anyhow::Result<()> {
    match incident_of(envelope, occurred_at_ms).map(|incident| incident.change) {
        Some(IncidentChange::Opened(write)) => announce(store, envelope, &write, tell).await,
        Some(IncidentChange::Recovered { .. }) | None => Ok(()),
    }
}

async fn announce(
    store: &Store,
    envelope: &Envelope,
    incident: &RuntimeIncidentWrite,
    tell: bool,
) -> anyhow::Result<()> {
    let RuntimeIncidentWrite {
        id: incident_id,
        classification,
        summary,
        ..
    } = incident;
    // A crash has nobody watching it end; an interruption is recovered.
    let interrupted = matches!(
        envelope.event,
        Event::Lifecycle {
            status: Status::Interrupted,
            ..
        }
    );
    if tell && !interrupted {
        let one = Occurrence::incident(&envelope.session_id, incident_id);
        store
            .record_occurrence(&one, incident.occurred_at_ms)
            .await?;
    }
    if let Some(error) = turn_error(envelope) {
        tracing::error!(
            incident_id,
            session_id = %envelope.session_id,
            classification,
            error,
            "agent turn failed"
        );
    } else {
        tracing::error!(
            incident_id,
            session_id = %envelope.session_id,
            classification,
            lifecycle_seq = envelope.seq,
            detail = summary,
            "runtime incident opened"
        );
    }
    Ok(())
}

/// The incidents of all rows that `commit` closes.
pub fn incidents_of(commit: &Commit) -> Vec<RowIncident> {
    let mut incidents = Vec::new();
    for session in &commit.sessions {
        let mut of_session = Vec::new();
        for row in &session.rows {
            let Some(payload) = &row.payload else {
                continue;
            };
            if !matches!(payload["kind"].as_str(), Some("turn_end" | "lifecycle")) {
                continue;
            }
            // A reader passes over such a row as well.
            let Ok(event) = serde_json::from_value(payload.clone()) else {
                continue;
            };
            let envelope = Envelope {
                session_id: session.session_id.clone(),
                seq: row.seq,
                event,
                cmid: None,
            };
            of_session.extend(incident_of(&envelope, commit.at_ms));
        }
        of_session.sort_by_key(|incident| incident.seq);
        incidents.append(&mut of_session);
    }
    incidents
}

fn turn_error(envelope: &Envelope) -> Option<&str> {
    match &envelope.event {
        Event::TurnEnd { stop_reason, .. } => stop_reason.strip_prefix("error: "),
        _ => None,
    }
}

/// What a row says about incidents.
fn incident_of(envelope: &Envelope, occurred_at_ms: i64) -> Option<RowIncident> {
    let change = |change| {
        Some(RowIncident {
            session_id: envelope.session_id.clone(),
            seq: envelope.seq,
            change,
        })
    };
    if let Some(error) = turn_error(envelope) {
        return change(IncidentChange::Opened(Box::new(failed_turn(
            envelope,
            occurred_at_ms,
            error,
        ))));
    }
    let Event::Lifecycle { status, detail } = &envelope.event else {
        return None;
    };
    if let Some(outcome) = lifecycle_incident_recovery_outcome(*status) {
        return change(IncidentChange::Recovered {
            at_ms: occurred_at_ms,
            outcome,
        });
    }
    if !matches!(status, Status::Crashed | Status::Interrupted) {
        return None;
    }
    let stopped = stopped_worker(envelope, occurred_at_ms, *status, detail.as_deref());
    change(IncidentChange::Opened(Box::new(stopped)))
}

fn failed_turn(envelope: &Envelope, occurred_at_ms: i64, error: &str) -> RuntimeIncidentWrite {
    let classification = classify_session_error(error);
    let (summary, truncated) = bounded_incident_summary(error);
    RuntimeIncidentWrite {
        id: format!("turn-error:{}:{}", envelope.session_id, envelope.seq),
        occurred_at_ms,
        source: "controller".to_owned(),
        classification: classification.to_owned(),
        severity: session_error_severity(classification).to_owned(),
        state: "failed".to_owned(),
        summary: summary.clone(),
        fingerprint: fingerprint(classification, error),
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
    }
}

fn stopped_worker(
    envelope: &Envelope,
    occurred_at_ms: i64,
    status: Status,
    detail: Option<&str>,
) -> RuntimeIncidentWrite {
    let crashed = status == Status::Crashed;
    let classification = if crashed {
        classify_crash_detail(detail)
    } else {
        classify_interruption_detail(detail)
    };
    let raw_summary = detail.unwrap_or(if crashed {
        "Runtime crashed without a diagnostic detail"
    } else {
        "Runtime was interrupted"
    });
    let refused = matches!(
        classification,
        "provider_refusal" | "provider_input_rejected"
    );
    let severity = if crashed && !refused {
        "critical"
    } else {
        "warning"
    };
    let (summary, truncated) = bounded_incident_summary(raw_summary);
    RuntimeIncidentWrite {
        id: format!("lifecycle:{}:{}", envelope.session_id, envelope.seq),
        occurred_at_ms,
        source: "controller".to_owned(),
        classification: classification.to_owned(),
        severity: severity.to_owned(),
        state: "active".to_owned(),
        summary: summary.clone(),
        fingerprint: fingerprint(classification, raw_summary),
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
    }
}

fn fingerprint(classification: &str, summary: &str) -> String {
    let digest = Sha256::digest(format!("{classification}:{summary}").as_bytes());
    format!("{digest:x}")
}
