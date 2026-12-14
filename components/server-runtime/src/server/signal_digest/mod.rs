//! Built-in daily Service Automation. Diagnostic state is a private atomic
//! checkpoint, independent of the product Store schema and raw log retention.
mod collect;
mod model;
#[cfg(test)]
mod tests;
mod triage;

use super::AppState;
use anyhow::{Context as _, Result};
use model::*;
use serde::Deserialize;
use serde_json::{Value, json};
use signal_codes::{SignalCode, io_cause, record_failure};
use std::collections::BTreeMap;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

const MAX_LEDGER_BYTES: u64 = 96 * 1024 * 1024;
static WRITER: Mutex<()> = Mutex::new(());
static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn ledger_path(state: &AppState) -> Result<PathBuf> {
    let root = state
        .service_config_path
        .parent()
        .context("Service data root unavailable")?
        .join("signal-digest");
    match std::fs::DirBuilder::new().mode(0o700).create(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    cowboy::logs::storage::private(&root, true)?;
    Ok(root.join("checkpoint.json"))
}

fn load(path: &std::path::Path) -> Result<Ledger> {
    match cowboy::logs::storage::private_read(path, MAX_LEDGER_BYTES) {
        Ok(bytes) => {
            let ledger: Ledger = serde_json::from_slice(&bytes)?;
            anyhow::ensure!(
                ledger.schema == 1
                    && ledger.days.len() <= RETENTION as usize
                    && ledger.triage.len() <= MAX_TRIAGE,
                "invalid signal checkpoint"
            );
            Ok(ledger)
        }
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(Ledger::default())
        }
        Err(error) => Err(error),
    }
}

fn save(path: &std::path::Path, ledger: &Ledger) -> Result<()> {
    anyhow::ensure!(
        serde_json::to_vec(ledger)?.len() as u64 <= MAX_LEDGER_BYTES,
        "signal checkpoint exceeds cap"
    );
    cowboy::logs::storage::atomic_json(path, ledger)
}
/// File I/O and serialization never run on the Controller's runtime lane.
/// The blocking closure owns the writer lock even if its caller is cancelled.
async fn checkpoint<T: Send + 'static>(
    path: PathBuf,
    mutate: impl FnOnce(&mut Ledger) -> Result<(T, bool)> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || {
        let _guard = WRITER
            .lock()
            .map_err(|error| anyhow::anyhow!("diagnostic writer lock: {error}"))?;
        let mut ledger = load(&path)?;
        let (value, dirty) = mutate(&mut ledger)?;
        if dirty {
            save(&path, &ledger)?;
        }
        Ok(value)
    })
    .await?
}

pub(super) fn report_api_failure(phase: &'static str, error: &anyhow::Error) {
    let cause = if let Some(error) = error.downcast_ref::<std::io::Error>() {
        io_cause(error)
    } else if let Some(error) = error.downcast_ref::<serde_json::Error>() {
        format!("json_{:?}", error.classify())
    } else {
        cowboy::logs::failure_reason(error).into()
    };
    record_failure(SignalCode::CowboySignalDigestFailed, phase, &cause);
}

fn configured_target(state: &AppState) -> Option<Target> {
    let session = state
        .service_config
        .get(&crate::config::schema::SIGNAL_DIGEST_TRIAGE_SESSION)
        .into_iter()
        .next()?;
    let meta = state.hub.session_info(&session)?.meta;
    if meta.closing
        || meta.trashed_at_ms.is_some()
        || meta.is_orchestrated_child()
        || (state.product_auth_enabled && meta.owner_user_id.is_none())
    {
        return None;
    }
    Some(Target {
        session,
        owner: meta
            .owner_user_id
            .as_deref()
            .map(cowboy::ui_logs::signal_owner_key),
        created_at: meta.created_at_ms?,
    })
}

fn next_day(ledger: &Ledger, today: i64) -> Option<i64> {
    let next = ledger
        .days
        .last()
        .map_or(today - 8, |day| day.day + 1)
        .max(today - RETENTION);
    (next < today).then_some(next)
}

fn settled_today(now: i64) -> i64 {
    now.saturating_sub(SETTLE_MS).div_euclid(DAY_MS)
}

async fn tick(state: &Arc<AppState>) -> Result<bool> {
    if !state
        .service_config
        .get(&crate::config::schema::SIGNAL_DIGEST_ENABLED)
    {
        return Ok(false);
    }
    let path = ledger_path(state)?;
    let now = chrono::Utc::now().timestamp_millis();
    let today = settled_today(now);
    let witness = Arc::clone(state);
    let next = checkpoint(path.clone(), move |ledger| {
        let before = (
            ledger.builds.current_web.clone(),
            ledger.builds.current_controller.clone(),
        );
        if let Err(error) = collect::observe_builds(&witness, &mut ledger.builds, now) {
            report_api_failure("build_witness", &error);
        }
        let changed = before
            != (
                ledger.builds.current_web.clone(),
                ledger.builds.current_controller.clone(),
            );
        Ok((next_day(ledger, today), changed))
    })
    .await?;
    if let Some(day) = next {
        let Some(collected) = collect::collect(state, day, now).await else {
            // Accepted earlier UI batches still own a writer interval.
            // Retry without advancing the durable day cursor or notice.
            return Ok(false);
        };
        checkpoint(path.clone(), move |ledger| {
            triage::apply_day(ledger, collected);
            Ok(((), true))
        })
        .await?;
    }
    deliver_latest(state, &path).await?;
    Ok(next.is_some())
}

pub(super) async fn run(state: Arc<AppState>) {
    let mut shutdown = state.shutdown.clone();
    loop {
        if *shutdown.borrow() {
            return;
        }
        let result = tokio::select! {
            result = tick(&state) => result,
            changed = shutdown.changed() => { if changed.is_err() || *shutdown.borrow() { return; } else { continue; } }
        };
        let delay = match result {
            Ok(true) => Duration::from_secs(1), // catch up missed days, bounded by retention
            Ok(false) => Duration::from_secs(30),
            Err(error) => {
                report_api_failure("daily_checkpoint", &error);
                Duration::from_secs(30)
            }
        };
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            changed = shutdown.changed() => { if changed.is_err() || *shutdown.borrow() { return; } }
        }
    }
}

fn notice_text(ledger: &Ledger, day: &Day, owner: Option<&str>) -> String {
    let findings = triage::findings(ledger, day, owner, triage::policy);
    let incomplete = day
        .coverage
        .iter()
        .filter(|source| !source.complete)
        .count();
    let date = chrono::DateTime::from_timestamp_millis(day.day * DAY_MS)
        .map(|date| date.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| day.day.to_string());
    let mut text = format!(
        "[Matrix] Typed failure digest for {date} UTC: {} findings; {incomplete} incomplete sources. Unknown coverage is not a pass. Read diagnostics.signal_digest for the bounded evidence and triage states.",
        findings.len()
    );
    for finding in findings.iter().take(12) {
        text.push_str(&format!(
            "\n- {}: {} observations, {} failures ({})",
            finding.code,
            finding.count,
            finding.failures,
            finding.flags.join(", ")
        ));
    }
    text
}

/// Durable notice submission uses the same acknowledged queue snapshot and
/// echo check as peer session notices. Checkpoint the immutable CMID before
/// an effect; recover precisely that identity, never mint another on timeout.
async fn deliver_latest(state: &AppState, path: &std::path::Path) -> Result<()> {
    let Some(target) = configured_target(state) else {
        return Ok(());
    };
    let pending_target = target.clone();
    let Some((day, cmid, text)) = checkpoint(path.to_path_buf(), move |ledger| {
        Ok(claim_latest_notice(
            ledger,
            &pending_target,
            chrono::Utc::now().timestamp_millis().div_euclid(DAY_MS),
        ))
    })
    .await?
    else {
        return Ok(());
    };
    let Some(store) = state.store.as_ref() else {
        return Ok(());
    };
    if !state
        .hub
        .ensure_resident(&target.session, "signal_digest")
        .await?
    {
        return Ok(());
    }
    let commit = super::peer_notices::begin_confirmed_notice(&state.hub, &target.session).await;
    if !configured_target(state).is_some_and(|current| same_target(&current, &target)) {
        return Ok(());
    }
    let meta = state
        .hub
        .session_info(&target.session)
        .context("triage Session no longer present")?
        .meta;
    if state
        .hub
        .session_runtime_reconciliation_pending(&target.session)
    {
        return Ok(());
    }
    // One durable `signal_digest` ledger row, written with the recipient's
    // queue copy; a trusted Cowboy echo of this cmid means it already landed.
    let spec = super::peer_notices::durable::Spec {
        sender: &target.session,
        owner: meta.owner_user_id.as_deref(),
        cmid: &cmid,
        kind: crate::store::PeerNoticeKind::SignalDigest,
        member_keys: Vec::new(),
        startup_failure_json: None,
        text: &text,
        watches: Vec::new(),
    };
    let row = match super::peer_notices::durable::stage(&state.hub, store, &commit, &spec).await? {
        super::peer_notices::durable::Staged::Queued { row_id } => Some(row_id),
        super::peer_notices::durable::Staged::Settled => None,
    };
    let received_target = target.clone();
    checkpoint(path.to_path_buf(), move |ledger| {
        if let Some(saved) = ledger.days.iter_mut().find(|saved| saved.day == day)
            && matches!(&saved.notice, Notice::Pending { target, cmid: prior, .. } if same_target(target, &received_target) && *prior == cmid)
        {
            saved.notice = Notice::Queued { target: received_target, cmid };
            Ok(((), true))
        } else { Ok(((), false)) }
    }).await?;
    drop(commit);
    if let Some(row) = row {
        super::peer_notices::wake_confirmed_notice(&state.hub, &target.session, &row);
    }
    Ok(())
}

fn claim_latest_notice(
    ledger: &mut Ledger,
    target: &Target,
    today: i64,
) -> (Option<(i64, String, String)>, bool) {
    let Some(index) = ledger.days.iter().position(|day| matches!(&day.notice, Notice::Pending { target: prior, .. } if same_target(prior, target)))
        .or_else(|| ledger.days.len().checked_sub(1)) else { return (None, false); };
    let day = &ledger.days[index];
    match &day.notice {
        Notice::Pending {
            target: prior,
            cmid,
            text,
        } if same_target(prior, target) => (Some((day.day, cmid.clone(), text.clone())), false),
        Notice::Unread if day.day == today - 1 => {
            let cmid = format!(
                "{}signal-digest:{}",
                crate::agent_model::PEER_NOTICE_PREFIX,
                uuid::Uuid::new_v4()
            );
            let text = notice_text(ledger, day, target.owner.as_deref());
            let number = day.day;
            ledger.days[index].notice = Notice::Pending {
                target: target.clone(),
                cmid: cmid.clone(),
                text: text.clone(),
            };
            (Some((number, cmid, text)), true)
        }
        _ => (None, false),
    }
}

fn same_target(a: &Target, b: &Target) -> bool {
    a.session == b.session && a.owner == b.owner && a.created_at == b.created_at
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestQuery {
    day: Option<i64>,
    offset: Option<usize>,
    limit: Option<usize>,
}

fn digest(ledger: &Ledger, query: DigestQuery, owner: Option<&str>) -> Value {
    let Some(day) = ledger
        .days
        .iter()
        .rev()
        .find(|day| query.day.is_none_or(|wanted| wanted == day.day))
    else {
        return json!({"schema":"matrix.signal-digest/v1","status":"no_digest","coverage_complete":false,"findings":[]});
    };
    let offset = query.offset.unwrap_or(0);
    let limit = query.limit.unwrap_or(40).clamp(1, 50);
    let findings = triage::findings(ledger, day, owner, triage::policy);
    let mut coverage = day.coverage.clone();
    if !day.settled() || day.expected_sources.is_empty() {
        coverage.push(Coverage::unavailable(
            "settlement",
            "settled_inventory_unproven",
        ));
    }
    // Coverage health remains visible, but no other owner's UI counts are.
    if owner.is_some() {
        for source in &mut coverage {
            if source.source.starts_with("ui") {
                source.traffic = day
                    .rows
                    .iter()
                    .filter(|r| r.source == source.source && r.visible(owner))
                    .map(|r| r.count)
                    .sum();
            }
        }
    }
    let complete = day.complete() && coverage.iter().all(|c| c.complete && c.traffic > 0);
    let unknown_code: u64 = day
        .rows
        .iter()
        .filter(|r| r.visible(owner) && r.submitted_code.is_some())
        .map(|r| r.count)
        .sum();
    let client_dropped: u64 = day
        .rows
        .iter()
        .filter(|r| r.visible(owner) && r.code == SignalCode::SignalsClientDropped.as_str())
        .map(|r| r.count)
        .sum();
    let mut loss_causes = BTreeMap::<String, u64>::new();
    for row in day
        .rows
        .iter()
        .filter(|row| row.visible(owner) && row.code == SignalCode::SignalsClientDropped.as_str())
    {
        let count = loss_causes.entry(row.path.clone()).or_default();
        *count = count.saturating_add(row.lost);
    }
    let client_dropped_total = loss_causes
        .values()
        .fold(0_u64, |sum, count| sum.saturating_add(*count));
    let status = match &day.notice {
        Notice::Unread => "unread",
        Notice::Pending { target, .. } if owner.is_none() || target.owner.as_deref() == owner => {
            "pending"
        }
        Notice::Queued { target, .. } if owner.is_none() || target.owner.as_deref() == owner => {
            "queued"
        }
        _ => "unread",
    };
    let mut value = json!({"schema":"matrix.signal-digest/v1","day":day.day,"from_ms":day.day*DAY_MS,"to_ms":(day.day+1)*DAY_MS,
        "status":if complete {"observed"} else {"incomplete_evidence"}, "coverage_complete":complete,
        "coverage":coverage,"unknown_code":unknown_code,"client_dropped_records":client_dropped,"client_dropped_total":client_dropped_total,"client_drop_causes":loss_causes,"notice":status,
        "retained_days":ledger.days.len(),"builds":{"controller":ledger.builds.current_controller,"web":ledger.builds.current_web},
        "finding_count":findings.len(),"next_offset":null,
        "findings":findings.iter().skip(offset).take(limit).collect::<Vec<_>>()});
    let mut returned = value["findings"].as_array().map_or(0, Vec::len);
    value["next_offset"] = (offset.saturating_add(returned) < findings.len())
        .then_some(offset.saturating_add(returned))
        .into();
    while returned > 1 && serde_json::to_vec(&value).is_ok_and(|bytes| bytes.len() > 12 * 1024) {
        if let Some(items) = value["findings"].as_array_mut() {
            items.pop();
        }
        returned -= 1;
        value["next_offset"] = Some(offset.saturating_add(returned)).into();
    }
    value
}

pub(super) async fn read(
    state: &AppState,
    scope: cowboy::observability_overview::PrincipalScope,
    query: DigestQuery,
) -> Result<Value> {
    let owner = match scope {
        cowboy::observability_overview::PrincipalScope::All => None,
        cowboy::observability_overview::PrincipalScope::Product(owner) => {
            Some(cowboy::ui_logs::signal_owner_key(&owner))
        }
    };
    let path = ledger_path(state)?;
    let permit = READERS
        .try_acquire()
        .map_err(|error| anyhow::anyhow!("digest_read_busy: {error}"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        Ok(digest(&load(&path)?, query, owner.as_deref()))
    })
    .await?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriageRequest {
    key: String,
    action: String,
    fixed_at_build: Option<String>,
    deployed_at: Option<i64>,
}

pub(super) async fn change(
    state: &Arc<AppState>,
    scope: cowboy::observability_overview::PrincipalScope,
    request: TriageRequest,
) -> Result<Value> {
    anyhow::ensure!(
        request.key.len() <= 256
            && request.action.len() <= 32
            && request
                .fixed_at_build
                .as_ref()
                .is_none_or(|build| build.len() <= 128),
        "triage request exceeds bound"
    );
    let owner = match scope {
        cowboy::observability_overview::PrincipalScope::All => None,
        cowboy::observability_overview::PrincipalScope::Product(owner) => {
            Some(cowboy::ui_logs::signal_owner_key(&owner))
        }
    };
    let path = ledger_path(state)?;
    let state = Arc::clone(state);
    checkpoint(path, move |ledger| {
        if let Err(error) = collect::observe_builds(
            &state,
            &mut ledger.builds,
            chrono::Utc::now().timestamp_millis(),
        ) {
            report_api_failure("build_witness", &error);
        }
        triage::update(
            ledger,
            &request.key,
            owner.as_deref(),
            &request.action,
            request.fixed_at_build.as_deref(),
            request.deployed_at,
        )?;
        Ok((
            json!({"key":request.key,"state":ledger.triage.get(&request.key).map(|t|&t.status)}),
            true,
        ))
    })
    .await
}
