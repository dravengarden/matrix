//! Web Push for ended runs (`docs/automations.md` §6), as effects: one finds
//! the owner's browsers, and then each browser gets one of its own.
//!
//! The keys are read by one query together with every condition: the owner's
//! exact enrollment, its payload version and its preferences.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};

use super::ledger::restored::REASON;
use super::now_ms;
use crate::actor_runtime::EffectRequest;
use crate::server::AppState;
use crate::web_push::{PushRequest, SubscriptionKeys, push_topic};

const MAX_ATTEMPTS: i64 = 5;

#[derive(Deserialize)]
struct Notice {
    run_id: String,
    category: String,
    headline: String,
    expires_at_ms: i64,
}

#[derive(Deserialize)]
struct Target {
    endpoint_sha256: String,
    generation: i64,
}

impl Notice {
    /// The owner and the automation, while the notice is still news.
    async fn unseen(&self, state: &AppState) -> Result<Option<(String, String)>> {
        if self.expires_at_ms <= now_ms() {
            return Ok(None);
        }
        let ledger = state.automations.ledger();
        let ledger = ledger.context("automations_unavailable")?;
        let run = ledger.get_automation_run(&self.run_id).await?;
        let unseen = run.filter(|run| run.seen_at_ms.is_none());
        Ok(unseen.map(|run| (run.owner_user_id, run.automation_id)))
    }
}

/// The browsers that want `payload`'s notice, for the Pack to push to.
pub(super) async fn targets(state: &AppState, payload: Value) -> Result<Option<Value>> {
    let notice: Notice = serde_json::from_value(payload)?;
    let Some((owner, _)) = notice.unseen(state).await? else {
        return Ok(None);
    };
    let store = state.store.as_ref().context("no durable storage")?;
    let targets = store
        .automation_push_targets(&owner, &notice.category)
        .await?;
    let targets: Vec<_> = targets
        .into_iter()
        .map(
            |(endpoint, generation)| json!({"endpoint_sha256": endpoint, "generation": generation}),
        )
        .collect();
    Ok(Some(json!({
        "run_id": notice.run_id, "category": notice.category, "headline": notice.headline,
        "expires_at_ms": notice.expires_at_ms, "targets": targets,
    })))
}

/// Push to one browser. An error means to try again later.
pub(super) async fn send(
    state: &AppState,
    request: &EffectRequest,
) -> Result<Result<(), &'static str>> {
    let notice: Notice = serde_json::from_value(request.payload.clone())?;
    let to: Target = serde_json::from_value(request.payload.clone())?;
    let Some((owner, automation)) = notice.unseen(state).await? else {
        return Ok(Err("seen or expired"));
    };
    let store = state.store.as_ref().context("no durable storage")?;
    let target = store
        .fetch_eligible_automation_delivery_target(
            &owner,
            &to.endpoint_sha256,
            to.generation,
            &notice.category,
        )
        .await?;
    let Some(target) = target else {
        return Ok(Err("not wanted any more"));
    };
    let title = match notice.category.as_str() {
        "failed" => "Automation failed",
        "needs_attention" => "Automation needs attention",
        _ => "Automation completed",
    };
    let tag = format!("cowboy-auto-{automation}");
    let payload = json!({
        "version": 2,
        "category": "automation_attention",
        "destinationKind": "automation_run",
        "automationId": automation,
        "runId": notice.run_id,
        "title": title,
        "body": notice.headline.chars().take(140).collect::<String>(),
        "tag": tag,
    })
    .to_string();
    let ttl = u64::try_from(notice.expires_at_ms.saturating_sub(now_ms()))
        .map_or(Duration::ZERO, Duration::from_millis);
    let keys = SubscriptionKeys {
        p256dh: target.p256dh,
        auth: target.auth,
    };
    let push = PushRequest {
        payload: payload.as_bytes(),
        urgent: notice.category != "completed",
        ttl,
        topic: &push_topic(&tag),
    };
    let sent = state.web_push.send(&target.endpoint, &keys, &push).await;
    let status = sent.map(|response| response.status);
    match status {
        Ok(status) if status.is_success() => Ok(Ok(())),
        Ok(status) if matches!(status.as_u16(), 404 | 410) => {
            // By generation, so that a late 410 never removes a new enrollment.
            let _ = store
                .remove_web_push_subscription_if_generation(
                    &to.endpoint_sha256,
                    target.subscription_generation,
                )
                .await;
            Ok(Err("the browser unsubscribed"))
        }
        Ok(status) if !retryable(status) => Ok(Err("the push service refused")),
        _ if request.attempt_generation >= MAX_ATTEMPTS => Ok(Err("the push service failed")),
        _ => bail!("the push service failed"),
    }
}

const RESTORE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const RESTORE_RETRY: Duration = Duration::from_secs(60);

/// What an owner reads after a restore: one notice for all automations. It
/// opens the app, not a run.
fn restore_notice(paused: usize) -> Value {
    json!({
        "version": 1,
        "test": true,
        "category": "automation_attention",
        "sessionId": "automations",
        "title": "Automations are paused",
        "body": format!("Matrix was {REASON}. Automations paused: {paused}. Resume those you still need."),
        "tag": "matrix-automations-restored",
    })
}

/// Tell each owner once that a restore paused automations. If the Controller
/// stops meanwhile, the same notice comes again and replaces the first.
pub(super) async fn tell_of_restore(state: Arc<AppState>) {
    if let Err(error) = tell_owners(&state).await {
        tracing::warn!(%error, "owners could not be told of the paused automations");
    }
}

async fn tell_owners(state: &AppState) -> Result<()> {
    let ledger = state.automations.ledger();
    let ledger = ledger.context("automations_unavailable")?;
    let owners = ledger.untold_of_restore().await?;
    if owners.is_empty() {
        return Ok(());
    }
    for (owner, paused) in owners {
        let payload = restore_notice(paused).to_string();
        let targets = ledger.automation_push_targets(&owner, "needs_attention");
        for (endpoint, generation) in targets.await? {
            for attempt in 1..=MAX_ATTEMPTS {
                let target = ledger.fetch_eligible_automation_delivery_target(
                    &owner,
                    &endpoint,
                    generation,
                    "needs_attention",
                );
                let Some(target) = target.await? else { break };
                let keys = SubscriptionKeys {
                    p256dh: target.p256dh,
                    auth: target.auth,
                };
                let push = PushRequest {
                    payload: payload.as_bytes(),
                    urgent: true,
                    ttl: RESTORE_TTL,
                    topic: &push_topic("matrix-automations-restored"),
                };
                match state.web_push.send(&target.endpoint, &keys, &push).await {
                    Ok(answer) if !retryable(answer.status) => break,
                    _ if attempt < MAX_ATTEMPTS => tokio::time::sleep(RESTORE_RETRY).await,
                    _ => tracing::warn!("a browser was not told of the paused automations"),
                }
            }
        }
    }
    ledger.told_of_restore().await
}

/// Whether the push service may take it later.
fn retryable(status: reqwest::StatusCode) -> bool {
    status.is_server_error() || matches!(status.as_u16(), 408 | 425 | 429)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The service worker drops a message that breaks these limits.
    #[test]
    fn the_notice_of_a_restore_fits_the_service_worker() {
        let notice = restore_notice(usize::MAX);
        assert!(notice["title"].as_str().unwrap().chars().count() <= 120);
        assert!(notice["body"].as_str().unwrap().chars().count() <= 240);
        assert_eq!(notice["version"], 1);
        assert_eq!(notice["test"], true, "opens the app and names no session");
    }
}
