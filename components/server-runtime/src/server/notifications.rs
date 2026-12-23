//! Task notification delivery and acknowledgement
//! (docs/task-notifications.md). One task turns due intents into frozen
//! deliveries, then sends those deliveries with retries. Everything it needs to
//! resume is in the store; presence alone is process-local, and losing it
//! delivers rather than withholds.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::watch;

mod place;
pub use place::{Place, connect, handlers};

use super::{AppState, AuthenticatedProductRequest, session_is_visible};
use crate::config::schema::NOTIFICATIONS_DELIVERY;
use crate::core::Event;
use crate::store::Store;
use crate::store::task_notifications::{
    Delivery, Intent, StoredSubscription,
    ledger::{Command, Outcome},
};
use crate::task_notifications::{
    APPROVAL_PREFIX, Category, Occurrence, PERMISSION_PREFIX, SUPERVISOR_QUOTA_PREFIX,
    subagent_outcome,
};
use crate::transcript_anchors::SUBAGENT_UPDATE;
use crate::web_push::{
    PushRequest, SubscriptionKeys, WebPushPreferences, WebPushSubscription, endpoint_sha256,
    push_topic, safe_session_id, validate_subscription,
};

const TICK: Duration = Duration::from_secs(1);
const BATCH: i64 = 200;
const MAX_ATTEMPTS: i64 = 5;
const FIRST_RETRY_MS: i64 = 5_000;
const LEASE_MS: i64 = 30_000;
const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
const PRUNE_EVERY_TICKS: u64 = 3_600;
const MEASURE_EVERY_TICKS: u64 = 60;
const OVERDUE_WARNING_SECONDS: i64 = 300;
const MARKER_MAX_BYTES: usize = 64;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Delivery counters, exported on `/metrics`. "Sent" is push-service
/// acceptance, never device presentation.
#[derive(Debug, Default)]
pub struct Counters {
    sent: AtomicU64,
    retried: AtomicU64,
    failed: AtomicU64,
    deferred: AtomicU64,
    expired: AtomicU64,
    /// Pushes of the Home started again without a report of the first try. The
    /// device may have had the first one.
    repeated: AtomicU64,
    /// Seconds since the oldest waiting work was due.
    overdue_seconds: AtomicU64,
    /// Where deliveries are kept: 0 nowhere, so none go out; 1 the main Store;
    /// 2 the Home.
    place: AtomicU64,
}

pub static COUNTERS: Counters = Counters {
    sent: AtomicU64::new(0),
    retried: AtomicU64::new(0),
    failed: AtomicU64::new(0),
    deferred: AtomicU64::new(0),
    expired: AtomicU64::new(0),
    repeated: AtomicU64::new(0),
    overdue_seconds: AtomicU64::new(0),
    place: AtomicU64::new(0),
};

impl Counters {
    pub fn prometheus(&self) -> String {
        [
            ("sent_total", "counter", &self.sent),
            ("retried_total", "counter", &self.retried),
            ("failed_total", "counter", &self.failed),
            ("deferred_total", "counter", &self.deferred),
            ("expired_total", "counter", &self.expired),
            ("repeated_total", "counter", &self.repeated),
            ("overdue_seconds", "gauge", &self.overdue_seconds),
            ("place", "gauge", &self.place),
        ]
        .iter()
        .map(|(name, kind, value)| {
            format!(
                "# TYPE cowboy_notification_{name} {kind}\ncowboy_notification_{name} {}\n",
                value.load(Ordering::Relaxed)
            )
        })
        .collect()
    }
}

/// Short-lived "this account is looking at that session" leases, per device.
#[derive(Default)]
pub struct Presence {
    /// Set once, by `connect`.
    place: watch::Sender<Option<Arc<Place>>>,
    leases: Mutex<HashMap<(String, String), (String, i64)>>,
}

impl Presence {
    fn renew(&self, user: &str, device: &str, session: &str, now: i64) {
        let mut leases = self.leases.lock();
        leases.retain(|_, (_, until)| *until > now);
        leases.insert(
            (user.to_owned(), device.to_owned()),
            (session.to_owned(), now.saturating_add(LEASE_MS)),
        );
    }

    fn release(&self, user: &str, device: &str) {
        self.leases
            .lock()
            .remove(&(user.to_owned(), device.to_owned()));
    }

    /// The latest expiry of the account's live leases on a session.
    fn held_until(&self, user: &str, session: &str, now: i64) -> Option<i64> {
        self.leases
            .lock()
            .iter()
            .filter(|((owner, _), (leased, until))| {
                owner == user && leased == session && *until > now
            })
            .map(|(_, (_, until))| *until)
            .max()
    }
}

/// Whether the owner may still hear about this session and has not seen it.
async fn deliverable(state: &AppState, store: &Store, intent: &Intent) -> anyhow::Result<bool> {
    let Some(user) = store.user_by_id(&intent.owner_user_id).await? else {
        return Ok(false);
    };
    if user.disabled_at_ms.is_some()
        || !session_is_visible(
            &state.hub,
            &super::product_principal(&state.hub, &user),
            &intent.session_id,
        )
    {
        return Ok(false);
    }
    if !intent.marker.is_empty()
        && store
            .task_acknowledged(
                &intent.owner_user_id,
                &intent.session_id,
                &intent.destination,
                &intent.marker,
            )
            .await?
    {
        return Ok(false);
    }
    // The completion notice is directed to the owning agent. A settled
    // delivery is not an extra human incident unless the refusal itself
    // requires human intervention.
    if intent.category == Category::Failure
        && let Some(call_id) = intent.destination.strip_prefix("call:")
        && let Some(notice) = store
            .call_notice_delivery(&intent.session_id, call_id)
            .await?
        && matches!(
            notice.state,
            crate::store::NoticeDeliveryState::Accepted
                | crate::store::NoticeDeliveryState::Consumed
        )
        && let Some(call) = store.managed_call(&intent.session_id, call_id).await?
        && !call.error.as_ref().is_some_and(|error| {
            matches!(
                error.code.as_str(),
                "authentication_required"
                    | "native_login_required"
                    | "all_accounts_out_of_quota"
                    | "astra_max_approval_required"
                    | "preset_approval_required"
                    | "machine_offline"
            )
        })
    {
        return Ok(false);
    }
    Ok(input_still_waits(state, intent))
}

fn input_still_waits(state: &AppState, intent: &Intent) -> bool {
    let key = &intent.dedupe_key;
    if let Some(rest) = key.strip_prefix(SUPERVISOR_QUOTA_PREFIX) {
        return super::session_supervisor::notification_still_waits(state, intent, rest);
    }
    if key.starts_with("peer-offline:") {
        return super::peer_notices::machine_offline(state, &intent.session_id);
    }
    if let Some(request) = key
        .strip_prefix("peer-input:")
        .and_then(|rest| rest.strip_prefix(&format!("{}:", intent.session_id)))
    {
        return state
            .hub
            .pending_attention_ids(&intent.session_id)
            .is_some_and(|(approvals, questions)| {
                approvals.iter().chain(&questions).any(|id| id == request)
            });
    }
    if let Some(rest) = key.strip_prefix(PERMISSION_PREFIX) {
        return rest
            .rsplit_once(':')
            .and_then(|(_, seq)| seq.parse().ok())
            .is_none_or(|seq| state.hub.permission_pending(&intent.session_id, seq));
    }
    if let Some(request) = key
        .strip_prefix(APPROVAL_PREFIX)
        .and_then(|rest| rest.strip_prefix(&format!("{}:", intent.session_id)))
    {
        return state
            .managed_calls
            .approval_waiting(&intent.session_id, request);
    }
    true
}

#[derive(Debug, PartialEq, Eq)]
enum InputDestination {
    Original,
    Parent { session: String, input: String },
    Resolved,
}

impl InputDestination {
    fn apply(&self, payload: &mut Value) {
        if let Self::Parent { session, input } = self {
            payload["sessionId"] = json!(session);
            payload["input"] = json!(input);
        }
    }
}

/// Resolve a permission's occurrence sequence even if its event left the
/// hot tail. The occurrence and event are committed in the same batch; the
/// live request set decides whether it still waits.
async fn pending_permission_id(
    hub: &crate::core::Hub,
    store: &Store,
    child: &str,
    seq: u64,
) -> anyhow::Result<Option<String>> {
    if let Some(id) = hub.pending_attention_request_at(child, seq, None) {
        return Ok(Some(id));
    }
    let (events, _, _) = store.history_page(child, seq.saturating_add(1), 1).await?;
    let durable_id = events.first().and_then(|row| match &row.event {
        Event::PermissionRequest { request_id, .. } if row.seq == seq => Some(request_id.as_str()),
        _ => None,
    });
    Ok(hub.pending_attention_request_at(child, seq, durable_id))
}

/// Retarget only real owner-input occurrences of a watched delegated child.
/// Keep the original intent, preferences, deduplication and delivery identity;
/// the destination is chosen again at every send (including retries).
async fn input_destination(
    state: &AppState,
    store: &Store,
    intent: &Intent,
) -> anyhow::Result<InputDestination> {
    let child = &intent.session_id;
    let key = &intent.dedupe_key;
    if intent.category != Category::Input || !state.hub.is_delegated_executor(child) {
        return Ok(InputDestination::Original);
    }
    let request = |prefix: &str| {
        key.strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix(child.as_str()))
            .and_then(|rest| rest.strip_prefix(':'))
    };
    let permission_seq = request(PERMISSION_PREFIX).and_then(|seq| seq.parse::<u64>().ok());
    let peer_input = request("peer-input:");
    let call_approval = request(APPROVAL_PREFIX);
    if permission_seq.is_none() && peer_input.is_none() && call_approval.is_none() {
        return Ok(InputDestination::Original);
    }
    let Some(user) = store.user_by_id(&intent.owner_user_id).await? else {
        return Ok(InputDestination::Resolved);
    };
    if user.disabled_at_ms.is_some() {
        return Ok(InputDestination::Resolved);
    }
    let principal = super::product_principal(&state.hub, &user);
    let parent = || {
        state
            .peer_watches
            .input_parent(&state.hub, &principal, child)
    };
    if parent().is_none() {
        return Ok(InputDestination::Original);
    }
    let id = if let Some(seq) = permission_seq {
        pending_permission_id(&state.hub, store, child, seq).await?
    } else if let Some(request) = peer_input {
        state
            .hub
            .pending_attention_ids(child)
            .and_then(|(approvals, questions)| {
                approvals
                    .into_iter()
                    .chain(questions)
                    .find(|id| id == request)
            })
    } else if let Some(request) = call_approval {
        let input = state
            .hub
            .session_info(child)
            .and_then(|info| super::peer_notices::call_approval_input(state, &info.meta));
        // The occurrence names the original call request, not its generated
        // approval id. Focus the same aggregate row as the watch projection.
        input
            .filter(|_| state.managed_calls.approval_waiting(child, request))
            .and_then(|input| input["request_id"].as_str().map(str::to_owned))
    } else {
        None
    };
    let Some(id) = id else {
        return Ok(InputDestination::Resolved);
    };
    // The owner or watch can have changed during a cold read. The fragment
    // carries an opaque request id, bounded to fit a push and the SW validator.
    let Some(session) = parent() else {
        return Ok(InputDestination::Original);
    };
    if !safe_session_id(child)
        || !safe_session_id(&session)
        || id.is_empty()
        || id.len() > 512
        || id.chars().any(char::is_control)
    {
        return Ok(InputDestination::Original);
    }
    Ok(InputDestination::Parent {
        session,
        input: format!("{child}:{id}"),
    })
}

fn preferences(subscription: &StoredSubscription) -> Option<WebPushPreferences> {
    serde_json::from_str(&subscription.preferences).ok()
}

/// The occurrence an event carries, committed in the event's own batch.
pub fn occurrence_of(envelope: &crate::core::Envelope) -> Option<Occurrence> {
    match &envelope.event {
        Event::PermissionRequest { .. } => {
            Some(Occurrence::permission(&envelope.session_id, envelope.seq))
        }
        // Only the snapshot that started a terminal occurrence names its own seq.
        Event::Update { update }
            if update.get("sessionUpdate").and_then(Value::as_str) == Some(SUBAGENT_UPDATE)
                && update.get("terminalSeq").and_then(Value::as_u64) == Some(envelope.seq) =>
        {
            let child = update.get("sessionId").and_then(Value::as_str)?;
            let category = subagent_outcome(update)?;
            Some(Occurrence::subagent(
                &envelope.session_id,
                child,
                envelope.seq,
                category,
            ))
        }
        _ => None,
    }
}

/// Turn due intents into deliveries with a frozen audience.
async fn expand(state: &AppState, store: &Store, place: &Place, now: i64) -> anyhow::Result<()> {
    for intent in store.due_intents(now, BATCH).await? {
        if intent.expires_at_ms <= now {
            COUNTERS.expired.fetch_add(1, Ordering::Relaxed);
            store.finish_intent(&intent.dedupe_key, "expired").await?;
            continue;
        }
        if !deliverable(state, store, &intent).await? {
            store.finish_intent(&intent.dedupe_key, "resolved").await?;
            continue;
        }
        let audience: Vec<String> = store
            .web_push_subscriptions(&intent.owner_user_id)
            .await?
            .iter()
            .filter(|subscription| {
                preferences(subscription)
                    .is_some_and(|prefs| prefs.wants(intent.category, &intent.session_id))
            })
            .map(|subscription| subscription.endpoint_sha256.clone())
            .collect();
        let key = intent.dedupe_key.clone();
        let audience = match place {
            Place::Main => audience,
            // The occurrence is only marked as taken here. If that fails it is
            // taken again, which changes nothing.
            Place::Home(home) => {
                home.take(intent, audience, now).await?;
                Vec::new()
            }
        };
        store.freeze_audience(&key, &audience, now).await?;
    }
    Ok(())
}

/// The display copy of one send. Agent text stays out unless the person asked
/// for session names.
fn copy(category: Category, count: usize, incident: bool) -> (String, &'static str) {
    let title = match (category, count) {
        (Category::Input, 1) => "Matrix needs your input".to_owned(),
        (Category::Input, _) => format!("{count} requests need your input"),
        (Category::Failure, 1) if incident => "Matrix session error".to_owned(),
        (Category::Failure, 1) => "A task failed".to_owned(),
        (Category::Failure, _) => format!("{count} tasks failed"),
        (Category::Completion, 1) => "A task finished".to_owned(),
        (Category::Completion, _) => format!("{count} tasks finished"),
    };
    let body = match category {
        Category::Input => "Review the pending request.",
        Category::Failure | Category::Completion => "Open the session for details.",
    };
    (title, body)
}

/// The notification one group of deliveries becomes. `category` stays a value
/// every shipped service worker renders.
fn payload(group: &[Delivery], show_names: bool, session_title: &str) -> (Value, String) {
    let first = &group[0].intent;
    let (tag, wire) = match first.category {
        Category::Input => (
            format!("cowboy-input-{}", &endpoint_sha256(&first.dedupe_key)[..16]),
            "permission",
        ),
        Category::Failure => (format!("cowboy-{}-failure", first.session_id), "error"),
        Category::Completion => (
            format!("cowboy-{}-completion", first.session_id),
            "completed",
        ),
    };
    let incident = first.dedupe_key.starts_with("incident:");
    let (title, generic) = if first.dedupe_key.starts_with(SUPERVISOR_QUOTA_PREFIX) {
        (
            "Session waiting on provider quota".into(),
            "Open the session for details.",
        )
    } else if first.dedupe_key.starts_with("peer-offline:") {
        (
            "Executor Machine is offline".into(),
            "Open the session for details.",
        )
    } else {
        copy(first.category, group.len(), incident)
    };
    let body = if show_names {
        format!(
            "{} — {generic}",
            session_title.chars().take(120).collect::<String>()
        )
    } else {
        generic.to_owned()
    };
    let mut message = json!({
        "version": 1,
        "category": wire,
        "sessionId": first.session_id,
        "title": title,
        "body": body,
        "tag": tag,
    });
    if group.len() == 1 && !first.destination.is_empty() {
        message["task"] = json!(first.destination);
    }
    (message, tag)
}

/// Later attempt, or the end of the road for this group.
fn retry(
    group: Vec<Delivery>,
    retry_after: Option<Duration>,
    now: i64,
) -> Vec<(Delivery, Outcome)> {
    let requested = retry_after
        .and_then(|delay| i64::try_from(delay.as_millis()).ok())
        .unwrap_or(0);
    let next = |delivery: Delivery| {
        let attempts = delivery.attempts + 1;
        if attempts >= MAX_ATTEMPTS {
            COUNTERS.failed.fetch_add(1, Ordering::Relaxed);
            return (delivery, Outcome::Failed);
        }
        COUNTERS.retried.fetch_add(1, Ordering::Relaxed);
        let backoff = FIRST_RETRY_MS.saturating_mul(1 << (attempts - 1));
        let at_ms = now.saturating_add(backoff.max(requested));
        (delivery, Outcome::Again { attempts, at_ms })
    };
    group.into_iter().map(next).collect()
}

/// Record outcomes in the main Store.
async fn record(store: &Store, outcomes: Vec<(Delivery, Outcome)>) -> anyhow::Result<()> {
    for (delivery, outcome) in outcomes {
        let (key, endpoint) = (&delivery.intent.dedupe_key, &delivery.endpoint_sha256);
        match (outcome.state(), outcome) {
            (Some(state), _) => store.finish_delivery(key, endpoint, state).await?,
            (None, Outcome::Again { attempts, at_ms }) => {
                store.retry_delivery(key, endpoint, attempts, at_ms).await?;
            }
            (None, _) => {}
        }
    }
    Ok(())
}

fn retryable(status: reqwest::StatusCode) -> bool {
    status.is_server_error() || matches!(status.as_u16(), 408 | 425 | 429)
}

/// Ask again whether each delivery is still wanted, then send the rest as one
/// push. Records nothing: an error before the send leaves all of them due.
async fn send_group(
    state: &AppState,
    store: &Store,
    endpoint: &str,
    group: Vec<Delivery>,
) -> anyhow::Result<Vec<(Delivery, Outcome)>> {
    let all = |group: Vec<Delivery>, outcome: Outcome| {
        let same = |delivery| (delivery, outcome.clone());
        group.into_iter().map(same).collect::<Vec<_>>()
    };
    // Sends are sequential: expiry, presence and backoff use this send's time.
    let now = now_ms();
    let Some(subscription) = store.web_push_subscription(endpoint).await? else {
        return Ok(all(group, Outcome::Dropped));
    };
    let Some(prefs) = preferences(&subscription) else {
        return Ok(all(group, Outcome::Dropped));
    };
    let mut live = Vec::with_capacity(group.len());
    let mut outcomes = Vec::new();
    for delivery in group {
        let intent = &delivery.intent;
        if intent.expires_at_ms <= now {
            COUNTERS.expired.fetch_add(1, Ordering::Relaxed);
            outcomes.push((delivery, Outcome::Dropped));
        } else if subscription.owner_user_id == intent.owner_user_id
            && prefs.wants(intent.category, &intent.session_id)
            && deliverable(state, store, intent).await?
        {
            live.push(delivery);
        } else {
            outcomes.push((delivery, Outcome::Dropped));
        }
    }
    let Some(first) = live.first() else {
        return Ok(outcomes);
    };
    // Input ignores presence: a request never depends on a row being noticed.
    if first.intent.category != Category::Input
        && let Some(until) = state.notifications.held_until(
            &first.intent.owner_user_id,
            &first.intent.session_id,
            now,
        )
    {
        COUNTERS
            .deferred
            .fetch_add(live.len() as u64, Ordering::Relaxed);
        outcomes.extend(live.into_iter().map(|delivery| {
            let attempts = delivery.attempts;
            (
                delivery,
                Outcome::Again {
                    attempts,
                    at_ms: until,
                },
            )
        }));
        return Ok(outcomes);
    }
    let title = state
        .hub
        .session_info(&first.intent.session_id)
        .map_or_else(|| "Session".to_owned(), |info| info.meta.title);
    let destination = input_destination(state, store, &first.intent).await?;
    if destination == InputDestination::Resolved {
        outcomes.extend(all(live, Outcome::Dropped));
        return Ok(outcomes);
    }
    let (mut message, tag) = payload(&live, prefs.show_session_names, &title);
    destination.apply(&mut message);
    let body = message.to_string();
    let ttl = live
        .iter()
        .map(|delivery| delivery.intent.expires_at_ms - now)
        .max()
        .and_then(|ms| u64::try_from(ms).ok())
        .map_or(Duration::ZERO, Duration::from_millis);
    let keys = SubscriptionKeys {
        p256dh: subscription.p256dh.clone(),
        auth: subscription.auth.clone(),
    };
    let request = PushRequest {
        payload: body.as_bytes(),
        urgent: first.intent.category == Category::Input,
        ttl,
        topic: &push_topic(&tag),
    };
    let sent = match state
        .web_push
        .send(&subscription.endpoint, &keys, &request)
        .await
    {
        Ok(response) if response.status.is_success() => {
            COUNTERS
                .sent
                .fetch_add(live.len() as u64, Ordering::Relaxed);
            all(live, Outcome::Sent)
        }
        Ok(response) if matches!(response.status.as_u16(), 404 | 410) => {
            store
                .remove_web_push_subscription(&subscription.endpoint_sha256)
                .await?;
            all(live, Outcome::Dropped)
        }
        Ok(response) if retryable(response.status) => {
            tracing::warn!(status = %response.status, "Web Push service asked to retry");
            retry(live, response.retry_after, now_ms())
        }
        Ok(response) => {
            tracing::warn!(status = %response.status, "Web Push service rejected notification");
            COUNTERS
                .failed
                .fetch_add(live.len() as u64, Ordering::Relaxed);
            all(live, Outcome::Failed)
        }
        Err(error) => {
            tracing::warn!(%error, "Web Push delivery failed");
            retry(live, None, now_ms())
        }
    };
    outcomes.extend(sent);
    Ok(outcomes)
}

/// Group due deliveries per installation: failures and completions of one
/// session become one notification; every request stays its own.
fn grouped(deliveries: Vec<Delivery>) -> BTreeMap<(String, String), Vec<Delivery>> {
    let mut groups: BTreeMap<(String, String), Vec<Delivery>> = BTreeMap::new();
    for delivery in deliveries {
        let intent = &delivery.intent;
        let group = match intent.category {
            Category::Input => intent.dedupe_key.clone(),
            category => format!("{}\n{}", intent.session_id, category.code()),
        };
        groups
            .entry((delivery.endpoint_sha256.clone(), group))
            .or_default()
            .push(delivery);
    }
    groups
}

async fn tick(state: &AppState, store: &Store, place: &Place, now: i64) -> anyhow::Result<()> {
    expand(state, store, place, now).await?;
    match place {
        Place::Main => {
            let deliveries = store.due_deliveries(now, BATCH).await?;
            for ((endpoint, _), group) in grouped(deliveries) {
                record(store, send_group(state, store, &endpoint, group).await?).await?;
            }
        }
        Place::Home(home) => {
            let room = home.room().await?;
            for ((endpoint, _), group) in
                grouped(home.due(now, BATCH).await?).into_iter().take(room)
            {
                let owner = group[0].intent.owner_user_id.clone();
                let push = Command::Push {
                    endpoint,
                    dedupe_keys: group
                        .into_iter()
                        .map(|delivery| delivery.intent.dedupe_key)
                        .collect(),
                };
                home.command(&owner, push).await?;
            }
        }
    }
    Ok(())
}

/// Measure how late delivery is. A lost push has no other sign.
async fn measure(store: &Store, place: &Place, on: bool, now: i64) -> anyhow::Result<()> {
    let due = if on {
        place.oldest_due(store).await?
    } else {
        None
    };
    let late = due.map_or(0, |due| now.saturating_sub(due).max(0) / 1_000);
    COUNTERS
        .overdue_seconds
        .store(late.unsigned_abs(), Ordering::Relaxed);
    if late > OVERDUE_WARNING_SECONDS {
        tracing::warn!(late, "a task notification waits too long");
    }
    Ok(())
}

pub async fn run(state: Arc<AppState>, mut shutdown: watch::Receiver<bool>) {
    let Some(store) = state.store.clone() else {
        return;
    };
    let mut place = state.notifications.place.subscribe();
    let place = tokio::select! {
        known = place.wait_for(Option::is_some) => known.ok().and_then(|place| place.clone()),
        _ = shutdown.wait_for(|stop| *stop) => return,
    };
    let Some(place) = place else { return };
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ticks: u64 = 0;
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { return; }
                continue;
            }
        }
        ticks = ticks.wrapping_add(1);
        let now = now_ms();
        let on = state.service_config.get(&NOTIFICATIONS_DELIVERY);
        if on && let Err(error) = tick(&state, &store, &place, now).await {
            tracing::warn!(%error, "task notification tick failed");
        }
        if ticks.is_multiple_of(MEASURE_EVERY_TICKS)
            && let Err(error) = measure(&store, &place, on, now).await
        {
            tracing::warn!(%error, "measuring task notifications failed");
        }
        if ticks.is_multiple_of(PRUNE_EVERY_TICKS)
            && let Err(error) = store.prune_notifications(now - RETENTION_MS).await
        {
            tracing::warn!(%error, "pruning task notifications failed");
        }
        if ticks.is_multiple_of(PRUNE_EVERY_TICKS)
            && let Place::Home(home) = &*place
            && let Err(error) = home.prune(now).await
        {
            tracing::warn!(%error, "pruning task notifications of the Home failed");
        }
    }
}

// --- Routes ------------------------------------------------------------------

pub async fn subscribe(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Json(mut subscription): Json<WebPushSubscription>,
) -> Response {
    subscription.preferences = subscription.preferences.migrated();
    if let Err(error) = validate_subscription(&subscription) {
        tracing::warn!(%error, "rejecting Web Push subscription");
        return (StatusCode::BAD_REQUEST, "invalid Web Push subscription").into_response();
    }
    let Some(store) = &state.store else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(preferences) = serde_json::to_string(&subscription.preferences) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let row = StoredSubscription {
        endpoint_sha256: endpoint_sha256(&subscription.endpoint),
        endpoint: subscription.endpoint,
        owner_user_id: authenticated.principal.user_id.clone(),
        p256dh: subscription.keys.p256dh,
        auth: subscription.keys.auth,
        preferences,
    };
    let enrolled = authenticated
        .cookie_session
        .as_ref()
        .map(|session| session.session_id.as_str());
    match store
        .upsert_web_push_subscription(&row, enrolled, now_ms())
        .await
    {
        Ok(()) => Json(json!({ "subscribed": true })).into_response(),
        Err(error) => {
            tracing::warn!(%error, "storing Web Push subscription");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Unsubscribe {
    endpoint: String,
}

pub async fn unsubscribe(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Json(request): Json<Unsubscribe>,
) -> Response {
    let Some(store) = &state.store else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let key = endpoint_sha256(&request.endpoint);
    // Knowing an endpoint does not let another account remove it.
    let owned = store
        .web_push_subscription(&key)
        .await
        .map(|row| row.is_some_and(|row| row.owner_user_id == authenticated.principal.user_id));
    let removed = match owned {
        Ok(true) => store.remove_web_push_subscription(&key).await,
        Ok(false) => Ok(()),
        Err(error) => Err(error),
    };
    match removed {
        Ok(()) => Json(json!({ "subscribed": false })).into_response(),
        Err(error) => {
            tracing::warn!(%error, "removing Web Push subscription");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceRenewal {
    device_id: String,
    session_id: String,
}

fn valid_device(device: &str) -> bool {
    safe_session_id(device)
}

pub async fn renew_presence(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Json(body): Json<PresenceRenewal>,
) -> Response {
    if !valid_device(&body.device_id)
        || !session_is_visible(&state.hub, &authenticated.principal, &body.session_id)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    state.notifications.renew(
        &authenticated.principal.user_id,
        &body.device_id,
        &body.session_id,
        now_ms(),
    );
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceRelease {
    device_id: String,
}

pub async fn release_presence(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Json(body): Json<PresenceRelease>,
) -> Response {
    state
        .notifications
        .release(&authenticated.principal.user_id, &body.device_id);
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acknowledge {
    task_key: String,
    marker: String,
}

/// The kind of a key that closes a notice whose delivery was never confirmed.
const NOTICE_CLOSED: &str = "notice_closed:";

/// The completion ID in a key of the kind [`NOTICE_CLOSED`].
fn closed_notice(task_key: &str) -> Option<&str> {
    task_key.strip_prefix(NOTICE_CLOSED)
}

/// A person closes a notice of their own session, and only one whose echo nobody
/// could read. The notice itself stays `unknown`: a late echo still settles it.
async fn refuse_closing(
    state: &AppState,
    store: &Store,
    authenticated: &AuthenticatedProductRequest,
    session_id: &str,
    completion_id: &str,
    marker: &str,
) -> Option<StatusCode> {
    let owned = state.hub.session_info(session_id).is_some_and(|info| {
        info.meta.owner_user_id.as_deref() == Some(authenticated.principal.user_id.as_str())
    });
    if !authenticated.is_person() || !owned {
        return Some(StatusCode::FORBIDDEN);
    }
    if marker != crate::store::ECHO_UNREADABLE {
        return Some(StatusCode::BAD_REQUEST);
    }
    match store
        .notice_echo_unreadable(session_id, completion_id)
        .await
    {
        Ok(true) => None,
        Ok(false) => Some(StatusCode::CONFLICT),
        Err(error) => {
            tracing::warn!(%error, "reading a notice to close");
            Some(StatusCode::SERVICE_UNAVAILABLE)
        }
    }
}

/// A task key of this session's shape. A task's row needs no further proof, since
/// it only ever affects its own account's view of a session it can see. Closing a
/// notice does: [`refuse_closing`].
fn valid_task_key(key: &str) -> bool {
    if let Some(id) = closed_notice(key) {
        return id.len() <= 300 && crate::agent_model::NoticeKind::from_cmid(id).is_some();
    }
    key.split_once(':').is_some_and(|(kind, id)| {
        (matches!(kind, "subagent" | "call" | "watch") && crate::transcript_anchors::valid_id(id))
            || (matches!(
                kind,
                "target_bg_command"
                    | "tier_b_durable"
                    | "managed_call"
                    | "native_acp"
                    | "tier_a_subagent"
                    | "direct_native_observed"
                    | "remote_claude_keeper"
            ) && id.len() <= 300
                && !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b':' || b == b'-' || b == b'_'))
    })
}

pub async fn acknowledge(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path(session_id): Path<String>,
    Json(body): Json<Acknowledge>,
) -> Response {
    if !session_is_visible(&state.hub, &authenticated.principal, &session_id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !valid_task_key(&body.task_key)
        || body.marker.is_empty()
        || body.marker.len() > MARKER_MAX_BYTES
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(store) = &state.store else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if let Some(notice) = closed_notice(&body.task_key)
        && let Some(refusal) = refuse_closing(
            &state,
            store,
            &authenticated,
            &session_id,
            notice,
            &body.marker,
        )
        .await
    {
        return refusal.into_response();
    }
    match store
        .acknowledge_task(
            &authenticated.principal.user_id,
            &session_id,
            &body.task_key,
            &body.marker,
            now_ms(),
        )
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => {
            tracing::warn!(%error, "storing task acknowledgement");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

/// The account's acknowledgements for the session bootstrap.
pub async fn acknowledgements(
    store: Option<&Store>,
    owner: &str,
    session_id: &str,
) -> Option<Value> {
    let rows = store?
        .content_reads()
        .task_acknowledgements(owner, session_id)
        .await
        .ok()?;
    Some(Value::Array(
        rows.into_iter()
            .map(|(task_key, marker)| json!({"task_key": task_key, "marker": marker}))
            .collect(),
    ))
}

#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "notifications_delivery_tests.rs"]
mod delivery_tests;

#[cfg(test)]
#[path = "notifications_closed_tests.rs"]
mod closed_tests;

#[cfg(test)]
mod delegated_inputs_tests {
    use super::*;
    use crate::server::capability_exposure::test_support::OWNER_ID;
    use crate::server::peer_notices::tests::{fixture, open_watch};

    fn intent(occurrence: Occurrence) -> Intent {
        Intent {
            dedupe_key: occurrence.dedupe_key,
            session_id: occurrence.session_id,
            owner_user_id: OWNER_ID.into(),
            category: occurrence.category,
            destination: occurrence.destination,
            marker: occurrence.marker,
            expires_at_ms: i64::MAX,
        }
    }

    fn permission(id: &str) -> Event {
        Event::PermissionRequest {
            request_id: id.into(),
            tool_call: json!({"title":"Shell"}),
            options: json!([]),
        }
    }

    fn mark_executor(hub: &crate::core::Hub, child: &str) {
        hub.set_setting(
            format!(
                "{}{child}",
                crate::core::settings_keys::DELEGATION_TASK_PREFIX
            ),
            json!({"planner":"planner","task_id":"t1"}),
        );
    }

    fn expected(id: &str) -> InputDestination {
        InputDestination::Parent {
            session: "planner".into(),
            input: format!("executor:{id}"),
        }
    }

    #[tokio::test]
    async fn delegated_input_notification_targets_the_parent_without_changing_its_intent() {
        let fixture = fixture().await;
        let state = &fixture.state;
        let hub = &state.hub;
        let store = state.store.as_ref().unwrap();
        fixture.add("planner", "codex", false).await;
        fixture.add("executor", "codex", false).await;
        hub.set_status("executor", crate::core::Status::Busy, None);
        hub.push("executor", permission(r#""native:req #1""#));
        let seq = hub.last_event_seq("executor").unwrap();
        let delivery = Delivery {
            intent: intent(Occurrence::permission("executor", seq)),
            endpoint_sha256: "device".into(),
            attempts: 0,
        };
        let (original, tag) = payload(std::slice::from_ref(&delivery), true, "Executor");
        assert_eq!(original["sessionId"], "executor");
        mark_executor(hub, "executor");
        assert_eq!(
            input_destination(state, store, &delivery.intent)
                .await
                .unwrap(),
            InputDestination::Original,
            "without an open watch"
        );
        let registration = open_watch(state, "executor");
        let route = input_destination(state, store, &delivery.intent)
            .await
            .unwrap();
        assert_eq!(route, expected(r#""native:req #1""#));
        let mut message = original.clone();
        route.apply(&mut message);
        assert_eq!(message["sessionId"], "planner");
        assert_eq!(message["input"], r#"executor:"native:req #1""#);
        assert_eq!(message["tag"], tag);
        assert_eq!(message["body"], original["body"]);
        assert_eq!(delivery.intent.session_id, "executor");

        let peer = intent(Occurrence {
            session_id: "executor".into(),
            dedupe_key: r#"peer-input:executor:"native:req #1""#.into(),
            category: Category::Input,
            destination: String::new(),
            marker: String::new(),
        });
        assert_eq!(input_destination(state, store, &peer).await.unwrap(), route);
        // A cancelled or answered child request must not send a stale alert.
        hub.push(
            "executor",
            Event::PermissionResolved {
                request_id: r#""native:req #1""#.into(),
                option_id: None,
            },
        );
        assert_eq!(
            input_destination(state, store, &peer).await.unwrap(),
            InputDestination::Resolved
        );
        assert_eq!(
            input_destination(state, store, &delivery.intent)
                .await
                .unwrap(),
            InputDestination::Resolved
        );
        hub.push("executor", permission(r#""native:req #1""#));
        assert_eq!(
            input_destination(state, store, &delivery.intent)
                .await
                .unwrap(),
            InputDestination::Resolved,
            "a reused native id is not the old occurrence"
        );

        // A watched but ordinary session, and a non-input task alert, retain
        // the previous payload and routing regardless of an open watch.
        fixture.add("ordinary", "codex", false).await;
        let _ordinary = open_watch(state, "ordinary");
        hub.push("ordinary", permission("1"));
        let ordinary = intent(Occurrence::permission(
            "ordinary",
            hub.last_event_seq("ordinary").unwrap(),
        ));
        let finished = intent(Occurrence::call(
            "executor",
            "call",
            Category::Completion,
            10,
        ));
        for intent in [ordinary, finished] {
            assert_eq!(
                input_destination(state, store, &intent).await.unwrap(),
                InputDestination::Original
            );
        }
        drop(registration);
        assert_eq!(
            input_destination(state, store, &peer).await.unwrap(),
            InputDestination::Original
        );
    }

    #[tokio::test]
    async fn delegated_input_notification_resolves_evicted_sequence_and_live_call_prompt() {
        let fixture = fixture().await;
        let state = &fixture.state;
        let hub = &state.hub;
        let store = state.store.as_ref().unwrap();
        fixture.add("planner", "codex", false).await;
        fixture.add("executor", "codex", false).await;
        hub.set_status("executor", crate::core::Status::Busy, None);
        mark_executor(hub, "executor");
        let _registration = open_watch(state, "executor");
        // Cold event and a native snapshot of the still-pending id, as
        // after a Controller restored only the suffix of a long turn.
        let seq = 10;
        store
            .upsert_event_batch(
                &[crate::core::Envelope {
                    session_id: "executor".into(),
                    seq,
                    cmid: None,
                    event: permission("cold"),
                }],
                &[("executor".to_owned(), seq + 1)].into(),
            )
            .await
            .unwrap();
        hub.reconcile_session_attention("executor", &["cold".into()]);
        let cold = intent(Occurrence::permission("executor", seq));
        assert_eq!(
            input_destination(state, store, &cold).await.unwrap(),
            expected("cold")
        );
        hub.reconcile_session_attention("executor", &[]);
        assert_eq!(
            input_destination(state, store, &cold).await.unwrap(),
            InputDestination::Resolved
        );

        let request: crate::managed_calls::Request = serde_json::from_value(json!({
            "schema":1, "request_id":"call-1", "purpose":"review", "instruction":"Review",
            "context":{"scope":"current-worktree"}, "access":"read-only", "conversation":{"mode":"fresh"}
        })).unwrap();
        let approvals = &state.managed_calls.approvals;
        let _ = approvals.refused("executor", &request, "codex", "calls_disabled");
        let view = approvals.view("executor", "codex").unwrap();
        let approval_id = view["request_ids"][0].as_str().unwrap();
        let call = intent(Occurrence::approval("executor", "call-1"));
        assert_eq!(
            input_destination(state, store, &call).await.unwrap(),
            expected(approval_id)
        );
        approvals.admitted("executor", "call-1");
        assert_eq!(
            input_destination(state, store, &call).await.unwrap(),
            InputDestination::Resolved
        );
    }
}
