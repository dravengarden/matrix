use anyhow::Result as MapResult;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::managed_calls::{Purpose, lifecycle::Record, review::RISK};
use crate::store::eval_facts::{
    EvalEnvelope, EvalLane, Family,
    events_map::{count, hmac_key, measure, set_dim},
};

use super::{
    BATCH, Classify, EvalFact, EvalTimeKey, Result, SourceDecode, Step, Store, StoreUnavailable,
    TimeScan, commit, cursor,
};

pub(super) async fn incident_step(store: &Store) -> Result<Step> {
    const LANE: &str = "execution_event";
    let scan: TimeScan = cursor(store, LANE).await?;
    let (since, through) = scan.bounds(24 * 3_600_000);
    let rows = store
        .incidents_received(
            since,
            through,
            (scan.after.at_ms, &scan.after.id),
            i64::from(BATCH),
        )
        .await
        .classify(StoreUnavailable)?;
    let mut facts = Vec::new();
    for row in &rows {
        let mut fact = EvalFact::new(
            Family::ExecutionEvent,
            EvalLane::Projector,
            row.occurred_ms,
            &(&row.id,),
        )
        .classify(SourceDecode)?;
        if let Some(session) = &row.session_id {
            fact.envelope = store
                .eval_session_envelope(session, None)
                .await
                .classify(StoreUnavailable)?;
        }
        fact.envelope.machine_id = row.machine_id.clone().or(fact.envelope.machine_id);
        set_dim(&mut fact, "kind", &row.classification);
        measure(&mut fact, "count", Some(1));
        facts.push(fact);
    }
    let last = rows.last().map(|row| EvalTimeKey {
        at_ms: row.received_ms,
        id: row.id.clone(),
        ..Default::default()
    });
    scan.finish(
        store,
        LANE,
        through,
        last,
        rows.len() == usize::from(BATCH),
        &facts,
    )
    .await
}

#[derive(Default, Deserialize, Serialize)]
struct CallsCursor {
    after: i64,
    through: Option<i64>,
    complete: bool,
}

pub(super) async fn call_step(store: &Store) -> Result<Step> {
    const LANE: &str = "delegation";
    let mut cursor: CallsCursor = cursor(store, LANE).await?;
    if cursor.complete {
        return Ok(Step::Complete);
    }
    let through = match cursor.through {
        Some(through) => through,
        None => {
            cursor.through = Some(
                store
                    .last_call_admission()
                    .await
                    .classify(StoreUnavailable)?,
            );
            // Freeze the upper bound before reading history. New calls have the live writer.
            commit(store, LANE, &cursor, &[]).await?;
            return Ok(Step::Work);
        }
    };
    let rows = store
        .ended_calls(cursor.after, through, i64::from(BATCH))
        .await
        .classify(StoreUnavailable)?;
    let mut facts = Vec::new();
    for row in &rows {
        let record = row.record().classify(SourceDecode)?;
        let envelope = store
            .eval_session_envelope(&record.placement.parent_session_id, None)
            .await
            .classify(StoreUnavailable)?;
        let key = store
            .eval_user_text_hmac_key()
            .await
            .classify(StoreUnavailable)?;
        facts.extend(call_facts(&record, envelope, &key).classify(SourceDecode)?);
    }
    cursor.complete = rows.len() < usize::from(BATCH);
    cursor.after = if cursor.complete {
        through
    } else {
        rows.last().map_or(cursor.after, |row| row.admission_order)
    };
    commit(store, LANE, &cursor, &facts).await?;
    Ok(if cursor.complete {
        Step::Complete
    } else {
        Step::Work
    })
}

fn call_facts(
    record: &Record,
    mut envelope: EvalEnvelope,
    hmac: &[u8; 32],
) -> MapResult<Vec<EvalFact>> {
    let at = record.finished_at_ms.unwrap_or(record.updated_at_ms);
    let mut fact = EvalFact::new(
        Family::Delegation,
        EvalLane::Projector,
        at,
        &(&record.call_id, "finished"),
    )?;
    let option = |key: &str| {
        record
            .configuration
            .as_ref()
            .and_then(|values| values.get(key))
            .cloned()
    };
    envelope.provider = Some(record.provider.clone());
    envelope.provider_version = record.provider_version.clone();
    envelope.model = option("model");
    envelope.effort = option("reasoning_effort").or_else(|| option("effort"));
    envelope.account_id = record
        .provider_account_id
        .as_ref()
        .map(|id| id.as_str().to_owned());
    envelope.machine_id = record
        .runtime_machine_id
        .clone()
        .or_else(|| Some(record.placement.machine_id.clone()));
    envelope.workspace_key = Some(hmac_key(hmac, record.placement.workspace_id.as_bytes()));
    fact.envelope = envelope.clone();
    set_dim(&mut fact, "event", "finished");
    set_dim(
        &mut fact,
        "purpose",
        match record.purpose {
            Purpose::Review => "review",
            Purpose::DesignReview => "design_review",
            Purpose::Analysis => "analysis",
            Purpose::ImageGenerate => "image_generate",
            Purpose::ImageEdit => "image_edit",
        },
    );
    set_dim(&mut fact, "state", record.state.code());
    set_dim(
        &mut fact,
        "risk",
        record.labels.get(RISK).map_or("none", String::as_str),
    );
    if let Some(preset) = &record.preset {
        set_dim(&mut fact, "preset", preset);
    }
    if let Some(error) = &record.error {
        set_dim(&mut fact, "error_code", &error.code);
    }
    let result = record.result.as_ref().unwrap_or(&Value::Null);
    let structured = &result["structured"];
    let verdict = structured["verdict"].as_str().unwrap_or("none");
    set_dim(&mut fact, "verdict", verdict);
    for (measure_name, usage_field) in [
        ("total_tokens", "total_tokens"),
        ("uncached_input", "uncached_input_tokens"),
        ("output", "output_tokens"),
    ] {
        measure(
            &mut fact,
            measure_name,
            result["usage"][usage_field].as_i64(),
        );
    }
    measure(
        &mut fact,
        "wall_ms",
        record.started_at_ms.map(|start| at.saturating_sub(start)),
    );

    let findings = record
        .purpose
        .is_review()
        .then(|| structured["findings"].as_array())
        .flatten();
    measure(
        &mut fact,
        "findings",
        findings.map(|findings| count(findings.len())),
    );
    let mut facts = vec![fact];
    for (index, finding) in findings.into_iter().flatten().enumerate() {
        if let Some(severity) = finding["severity"].as_str() {
            facts.push(finding_fact(
                record, at, index, finding, severity, &envelope, hmac,
            )?);
        }
    }
    Ok(facts)
}

fn finding_fact(
    call: &Record,
    at: i64,
    index: usize,
    finding: &Value,
    severity: &str,
    envelope: &EvalEnvelope,
    hmac: &[u8; 32],
) -> MapResult<EvalFact> {
    let mut fact = EvalFact::new(
        Family::ReviewFinding,
        EvalLane::Projector,
        at,
        &(&call.call_id, index),
    )?;
    fact.envelope = envelope.clone();
    set_dim(&mut fact, "severity", severity);
    let path = finding["file"].as_str().filter(|path| !path.is_empty());
    fact.dims
        .insert("has_location".into(), json!(path.is_some()));
    if let Some(path) = path {
        fact.dims
            .insert("path_key".into(), json!(hmac_key(hmac, path.as_bytes())));
        measure(&mut fact, "line_start", finding["line_start"].as_i64());
        measure(&mut fact, "line_end", finding["line_end"].as_i64());
    }
    Ok(fact)
}
