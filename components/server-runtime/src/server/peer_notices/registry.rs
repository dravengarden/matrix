//! Read-only projection of the live completion watches. An admitted Slot
//! bounds the lifetime of each registration, including its spawned task.
use super::*;
use crate::core::SessionMeta;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicU64;
use std::time::{SystemTime, UNIX_EPOCH};

type Key = (String, String);

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WatchState {
    Queued,
    Running,
}

impl WatchState {
    pub(super) fn from_progress(progress: &PromptProgress) -> Self {
        match progress {
            PromptProgress::Running => Self::Running,
            _ => Self::Queued,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Attention {
    Approval,
    Question,
    Offline,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(super) struct Observation {
    pub state: WatchState,
    pub attention: Option<Attention>,
    pub inputs: Vec<Value>,
}

#[derive(Clone, Serialize)]
struct WatchReminder {
    kind: Reminder,
    at_ms: u64,
}

#[derive(Clone, Serialize)]
struct Row {
    #[serde(skip)]
    token: u64,
    #[serde(skip)]
    owner: Option<String>,
    sender: String,
    target: String,
    prompt: String,
    kind: String,
    task_id: Option<String>,
    started_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    attention_since_ms: Option<u64>,
    #[serde(flatten)]
    observed: Observation,
    last_reminder: Option<WatchReminder>,
}

#[derive(Default)]
pub(in crate::server) struct Registry {
    entries: parking_lot::Mutex<HashMap<Key, Row>>,
    sequence: AtomicU64,
    publishing: parking_lot::Mutex<()>,
    waves: wave::Waves,
    handoffs: tokio::sync::Notify,
    pub(super) leased: leased::Leases,
    pub(super) inline_handoffs: parking_lot::Mutex<HashMap<Key, tokio::sync::oneshot::Sender<()>>>,
}

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::server) struct WatchedTarget {
    pub target: String,
    pub prompt: String,
    pub task_id: Option<String>,
    pub started_at_ms: i64,
}

impl Registry {
    pub fn has_open_watch_for_target(&self, target: &str) -> bool {
        self.entries.lock().keys().any(|(t, _)| t == target)
    }

    #[cfg(test)]
    pub(in crate::server) fn insert_watch_for_test(
        &self,
        sender: &str,
        owner: &str,
        target: &str,
        prompt: &str,
        task_id: Option<&str>,
        started_at_ms: i64,
    ) {
        let token = self.sequence.fetch_add(1, Ordering::Relaxed);
        let key = (target.to_owned(), prompt.to_owned());
        self.entries.lock().insert(
            key,
            Row {
                token,
                owner: Some(owner.to_owned()),
                sender: sender.to_owned(),
                target: target.to_owned(),
                prompt: prompt.to_owned(),
                kind: "prompt".into(),
                task_id: task_id.map(str::to_owned),
                started_at_ms: u64::try_from(started_at_ms).unwrap_or_default(),
                attention_since_ms: None,
                observed: Observation {
                    state: WatchState::Queued,
                    attention: None,
                    inputs: Vec::new(),
                },
                last_reminder: None,
            },
        );
    }

    /// Read-only list of open peer watches initiated by `sender` for `owner`.
    pub(in crate::server) fn watched_targets_for_sender(
        &self,
        sender: &str,
        owner: &str,
    ) -> Vec<WatchedTarget> {
        let mut rows: Vec<_> = self
            .entries
            .lock()
            .values()
            .filter(|row| row.sender == sender && row.owner.as_deref() == Some(owner))
            .map(|row| WatchedTarget {
                target: row.target.clone(),
                prompt: row.prompt.clone(),
                task_id: row.task_id.clone(),
                started_at_ms: i64::try_from(row.started_at_ms).unwrap_or(0),
            })
            .collect();
        rows.sort_unstable_by(|left, right| {
            left.started_at_ms
                .cmp(&right.started_at_ms)
                .then_with(|| left.target.cmp(&right.target))
                .then_with(|| left.prompt.cmp(&right.prompt))
        });
        rows
    }

    pub(in crate::server) fn has_open_watch_for_sender(&self, sender: &str) -> bool {
        Self::open_count_for_sender(&self.entries.lock(), sender) > 0
    }

    fn open_count_for_sender(entries: &HashMap<Key, Row>, sender: &str) -> usize {
        entries.values().filter(|row| row.sender == sender).count()
    }

    /// A fresh owner prompt or a sibling needing attention ends the current
    /// delivery barrier without waiting for the remaining children.
    pub(in crate::server) fn flush_for_sender(&self, sender: &str) {
        self.waves.flush(sender);
    }

    pub(in crate::server) fn delegated_codex_targets(
        &self,
        hub: &Hub,
        parent: &SessionMeta,
    ) -> HashSet<String> {
        self.entries
            .lock()
            .values()
            .filter(|row| row.sender == parent.id && row.owner == parent.owner_user_id)
            .filter(|row| {
                super::super::sol_delegation::gate::delegated_codex(
                    hub,
                    &row.sender,
                    row.owner.as_deref(),
                    &row.target,
                )
            })
            .map(|row| row.target.clone())
            .collect()
    }

    /// Choose an open, visible parent watch at send time, not from a frozen
    /// notification intent. Both endpoints must still belong to the watch's
    /// owner, even for a principal allowed to see other owners' sessions.
    pub(in crate::server) fn input_parent(
        &self,
        hub: &Hub,
        principal: &ProductPrincipal,
        child: &str,
    ) -> Option<String> {
        let delegation = hub.setting(&format!(
            "{}{child}",
            crate::core::settings_keys::DELEGATION_TASK_PREFIX
        ))?;
        let target = hub.session_info(child)?.meta;
        if target.owner_user_id.as_deref() != Some(principal.user_id.as_str())
            || !input_visible(principal, &target)
        {
            return None;
        }
        let planner = delegation["planner"].as_str();
        self.entries
            .lock()
            .values()
            .filter(|row| row.target == child && row.owner == target.owner_user_id)
            .filter(|row| {
                hub.session_info(&row.sender).is_some_and(|info| {
                    info.meta.owner_user_id == row.owner && input_visible(principal, &info.meta)
                })
            })
            // Prefer the original planner, otherwise the oldest open watch.
            .min_by_key(|row| (planner != Some(row.sender.as_str()), row.token))
            .map(|row| row.sender.clone())
    }

    /// Resolve the oldest open same-owner writable watch sender for a child
    /// session, preferring the persisted planner when still open and writable.
    pub(in crate::server) fn open_watch_planner_for_owner(
        &self,
        hub: &Hub,
        owner: &str,
        child: &str,
        preferred: Option<&str>,
    ) -> Option<String> {
        self.entries
            .lock()
            .values()
            .filter(|row| row.target == child && row.owner.as_deref() == Some(owner))
            .filter(|row| {
                hub.session_info(&row.sender).is_some_and(|info| {
                    let meta = &info.meta;
                    meta.owner_user_id.as_deref() == Some(owner)
                        && !meta.system
                        && !meta.closing
                        && meta.trashed_at_ms.is_none()
                        && !hub.is_managed_child(&meta.id)
                })
            })
            .min_by_key(|row| (preferred != Some(row.sender.as_str()), row.token))
            .map(|row| row.sender.clone())
    }

    /// Hold the registry fence through the synchronous hibernation admission.
    /// A concurrent watch registration cannot slip between the final check
    /// and command enqueue.
    pub fn without_open_watch_for_target<T>(
        &self,
        target: &str,
        admit: impl FnOnce() -> T,
    ) -> Option<T> {
        let entries = self.entries.lock();
        if entries.keys().any(|(t, _)| t == target) {
            return None;
        }
        Some(admit())
    }

    fn add(
        &self,
        watch: &Watch,
        progress: &PromptProgress,
        task_id: Option<String>,
    ) -> (Key, u64, Option<String>) {
        let token = self.sequence.fetch_add(1, Ordering::Relaxed);
        let key = (watch.record.target.clone(), watch.record.prompt.clone());
        let mut entries = self.entries.lock();
        let prior = entries.insert(
            key.clone(),
            Row {
                token,
                owner: watch.record.owner.clone(),
                sender: watch.record.sender.clone(),
                target: watch.record.target.clone(),
                prompt: watch.record.prompt.clone(),
                kind: watch.record.kind.clone(),
                task_id,
                started_at_ms: u64::try_from(watch.record.started_at_ms).unwrap_or_default(),
                attention_since_ms: None,
                observed: Observation {
                    state: WatchState::from_progress(progress),
                    attention: None,
                    inputs: Vec::new(),
                },
                last_reminder: None,
            },
        );
        if let Some(row) = &prior
            && row.sender != watch.record.sender
            && Self::open_count_for_sender(&entries, &row.sender) == 0
        {
            self.waves.flush(&row.sender);
        }
        (key, token, prior.map(|row| row.sender))
    }

    fn update(
        &self,
        key: &Key,
        token: u64,
        observed: Observation,
        reminder: Option<Reminder>,
    ) -> bool {
        let mut entries = self.entries.lock();
        let Some(row) = entries.get_mut(key).filter(|row| row.token == token) else {
            return false;
        };
        if row.observed == observed && reminder.is_none() {
            return false;
        }
        if row.observed.attention != observed.attention {
            row.attention_since_ms = observed.attention.map(|_| now_ms());
        }
        row.observed = observed;
        if let Some(kind) = reminder {
            row.last_reminder = Some(WatchReminder {
                kind,
                at_ms: now_ms(),
            });
        }
        true
    }

    fn remove(&self, key: &Key, token: u64) -> bool {
        let mut entries = self.entries.lock();
        if entries.get(key).is_some_and(|row| row.token == token) {
            let row = entries.remove(key).unwrap();
            if Self::open_count_for_sender(&entries, &row.sender) == 0 {
                self.waves.flush(&row.sender);
            }
            return true;
        }
        false
    }

    fn retarget(&self, key: &Key, token: u64, sender: &str) {
        let mut entries = self.entries.lock();
        let Some(row) = entries.get_mut(key).filter(|row| row.token == token) else {
            return;
        };
        let previous = std::mem::replace(&mut row.sender, sender.to_owned());
        if Self::open_count_for_sender(&entries, &previous) == 0 {
            self.waves.flush(&previous);
        }
    }

    /// Wake every watch so one of a just-replaced session moves at once.
    pub(in crate::server) fn handoff_changed(&self) {
        self.handoffs.notify_waiters();
    }

    pub(super) async fn handoff(&self) {
        self.handoffs.notified().await;
    }

    fn settle(
        &self,
        hub: &Hub,
        key: &Key,
        token: u64,
        notice: wave::Notice,
        deferrable: bool,
    ) -> wave::Ticket {
        let mut entries = self.entries.lock();
        if entries.get(key).is_some_and(|row| row.token == token) {
            entries.remove(key);
        }
        let open = Self::open_count_for_sender(&entries, &notice.record.sender);
        // Do not publish an intermediate zero-open state before joining the
        // last notice to its siblings.
        self.waves.push(hub, notice, deferrable, open)
    }

    fn publish(&self, hub: &Hub, sender: &str) {
        let _publish = self.publishing.lock();
        let owner = hub
            .session_info(sender)
            .and_then(|info| info.meta.owner_user_id);
        let rows = self.snapshot(sender, owner.as_deref());
        let summary = awaiting(hub, rows.iter());
        hub.set_peer_awaiting(sender, summary);
        hub.broadcast_peer_watches_updated(sender);
    }

    fn snapshot(&self, sender: &str, owner: Option<&str>) -> Vec<Row> {
        let mut rows: Vec<_> = self
            .entries
            .lock()
            .values()
            .filter(|row| row.sender == sender && row.owner.as_deref() == owner)
            .cloned()
            .collect();
        rows.sort_unstable_by_key(|row| row.token);
        rows
    }
}

fn input_visible(principal: &ProductPrincipal, meta: &SessionMeta) -> bool {
    !meta.closing && meta.trashed_at_ms.is_none() && principal_can_see_session_meta(principal, meta)
}

fn awaiting<'a>(
    hub: &Hub,
    rows: impl Iterator<Item = &'a Row>,
) -> Option<cowboy::model::SessionAwaiting> {
    let mut summary = cowboy::model::SessionAwaiting {
        delegations: 0,
        oldest_started_at_ms: u64::MAX,
        needs_owner: false,
        inputs: 0,
    };
    let mut inputs = HashSet::new();
    for row in rows {
        summary.delegations += 1;
        summary.oldest_started_at_ms = summary.oldest_started_at_ms.min(row.started_at_ms);
        summary.needs_owner |= row.observed.attention.is_some();
        // A target can have several simultaneous watches (e.g. a queued
        // follow-up); count its pending inputs once, not once per prompt.
        if !row.observed.inputs.is_empty()
            && hub.session_info(&row.target).is_some_and(|info| {
                info.meta.owner_user_id == row.owner
                    && !info.meta.closing
                    && info.meta.trashed_at_ms.is_none()
            })
        {
            for input in &row.observed.inputs {
                if let (Some(kind), Some(request)) =
                    (input["kind"].as_str(), input["request_id"].as_str())
                {
                    inputs.insert((
                        row.target.as_str(),
                        kind,
                        // The aggregate call prompt may have a refreshed first
                        // id on one watch while another still has its prior view.
                        if kind == "call_approval" { "" } else { request },
                    ));
                }
            }
        }
    }
    summary.inputs = u32::try_from(inputs.len()).unwrap_or(u32::MAX);
    summary.needs_owner |= summary.inputs != 0;
    (summary.delegations > 0).then_some(summary)
}

pub(super) struct Registration {
    state: Arc<AppState>,
    _slot: Slot,
    /// Changes once its session is replaced and the watch moves with the work.
    sender: parking_lot::Mutex<String>,
    key: Key,
    token: u64,
}

impl Registration {
    pub(super) fn new(state: Arc<AppState>, slot: Slot, watch: &Watch) -> Self {
        let progress = state
            .hub
            .prompt_progress(&watch.record.target, &watch.record.prompt);
        let sender = watch.record.sender.clone();
        let task_id = state
            .hub
            .setting(&format!(
                "{}{}",
                crate::core::settings_keys::DELEGATION_TASK_PREFIX,
                watch.record.target
            ))
            .and_then(|setting| setting["task_id"].as_str().map(str::to_owned));
        let (key, token, previous_sender) = state.peer_watches.add(watch, &progress, task_id);
        state.peer_watches.publish(&state.hub, &sender);
        if let Some(previous) = previous_sender.filter(|previous| *previous != sender) {
            state.peer_watches.publish(&state.hub, &previous);
        }
        Self {
            state,
            _slot: slot,
            sender: parking_lot::Mutex::new(sender),
            key,
            token,
        }
    }

    pub(super) async fn refresh_attention(&self) {
        let mut frames = self.state.hub.subscribe();
        self.refresh_live();
        loop {
            let relevant = match frames.recv().await {
                Ok(frame) => match frame.outbound() {
                    crate::core::Outbound::SessionUpdated { session } => session.id == self.key.0,
                    crate::core::Outbound::Event { envelope } => {
                        envelope.session_id == self.key.0
                            && matches!(
                                envelope.event,
                                Event::PermissionRequest { .. }
                                    | Event::PermissionResolved { .. }
                                    | Event::TurnEnd { .. }
                                    | Event::Lifecycle { .. }
                            )
                    }
                    crate::core::Outbound::CallApproval { session_id, .. } => {
                        session_id == &self.key.0
                    }
                    crate::core::Outbound::Machines { .. } => true,
                    _ => false,
                },
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            };
            if relevant {
                self.refresh_live();
            }
        }
    }

    fn refresh_live(&self) {
        let state = &self.state;
        let observed = observe_executor(state, &self.key.0, false);
        let offline = advisories::machine_offline(state, &self.key.0);
        let changed = {
            let mut entries = state.peer_watches.entries.lock();
            let Some(row) = entries
                .get_mut(&self.key)
                .filter(|row| row.token == self.token)
            else {
                return;
            };
            let next = observed.into_watch(row.observed.state, offline);
            if row.observed == next {
                false
            } else {
                row.observed = next;
                true
            }
        };
        if changed {
            self.publish();
        }
    }

    fn publish(&self) {
        let sender = self.sender.lock().clone();
        self.state.peer_watches.publish(&self.state.hub, &sender);
    }

    /// Report the rest of this watch to the session that took over.
    pub(super) fn retarget(&self, sender: &str) {
        let previous = std::mem::replace(&mut *self.sender.lock(), sender.to_owned());
        self.state
            .peer_watches
            .retarget(&self.key, self.token, sender);
        self.state.peer_watches.publish(&self.state.hub, &previous);
        self.publish();
    }

    pub(super) fn observe(&self, observed: Observation, reminder: Option<Reminder>) {
        let observed = observe_executor(&self.state, &self.key.0, false).into_watch(
            observed.state,
            observed.attention == Some(Attention::Offline),
        );
        if self
            .state
            .peer_watches
            .update(&self.key, self.token, observed, reminder)
        {
            self.publish();
        }
    }
}

impl Registration {
    pub(super) fn hide(&self) {
        if self.state.peer_watches.remove(&self.key, self.token) {
            self.publish();
        }
    }

    pub(super) fn settle(&self, notice: wave::Notice, deferrable: bool) -> wave::Ticket {
        let ticket = self.state.peer_watches.settle(
            &self.state.hub,
            &self.key,
            self.token,
            notice,
            deferrable,
        );
        self.publish();
        ticket
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.hide();
    }
}

fn read_snapshot(
    registry: &Registry,
    hub: &Hub,
    principal: &ProductPrincipal,
    sender: &str,
    preset_for: impl Fn(&SessionMeta) -> Option<String>,
    approval_for: impl Fn(&SessionMeta) -> Option<Value>,
) -> Response {
    let Some(info) = hub
        .session_info(sender)
        .filter(|info| principal_can_see_session_meta(principal, &info.meta))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let child_inputs = folded_child_inputs(hub, principal, &info.meta, &approval_for);
    let owner = info.meta.owner_user_id;
    let watches: Vec<_> = registry
        .snapshot(sender, owner.as_deref())
        .into_iter()
        .filter_map(|mut row| {
            let target = hub.session_info(&row.target)?.meta;
            if target.owner_user_id != owner || !principal_can_see_session_meta(principal, &target)
            {
                return None;
            }
            row.observed = observe_executor_live(hub, &row.target, false, &approval_for)
                .into_watch(
                    row.observed.state,
                    row.observed.attention == Some(Attention::Offline),
                );
            if !input_visible(principal, &target) {
                row.observed.inputs.clear();
            }
            Some(WatchView {
                row,
                preset: preset_for(&target),
                provider: target.provider.clone(),
                model: config_text(hub, &target.id, "model"),
                reasoning: ["reasoning_effort", "effort", "thought_level"]
                    .iter()
                    .find_map(|id| config_text(hub, &target.id, id)),
            })
        })
        .collect();
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "watches": watches, "child_inputs": child_inputs })),
    )
        .into_response()
}

#[derive(Serialize)]
struct ChildInput {
    child: String,
    task: String,
    relation: &'static str,
    input: Value,
}

fn folded_child_inputs(
    hub: &Hub,
    principal: &ProductPrincipal,
    parent: &SessionMeta,
    approval_for: impl Fn(&SessionMeta) -> Option<Value>,
) -> Vec<ChildInput> {
    use crate::core::SessionParentRelation;

    // Unlike ordinary watch observation, in-place child inputs are only an
    // owner's own presentation. A broad Owner role does not cross the owner
    // boundary, even for parents it can otherwise see.
    let visible = |meta: &SessionMeta| {
        meta.owner_user_id.as_deref() == Some(principal.user_id.as_str())
            && input_visible(principal, meta)
    };
    let mut rows = Vec::new();
    for child in hub.sidebar_children(&parent.id, visible) {
        let relation = match child.parent_relation {
            Some(SessionParentRelation::Delegation) => "delegation",
            Some(SessionParentRelation::Spawned) => "spawned",
            None if child.parent_session_id.is_some() => "spawned",
            None => "forked",
        };
        let task = child
            .delegation_task_id
            .as_deref()
            .filter(|task| !task.is_empty())
            .unwrap_or(if child.title.is_empty() {
                &child.id
            } else {
                &child.title
            });
        for input in hub
            .pending_attention_inputs(&child.id)
            .into_iter()
            .chain(approval_for(&child))
        {
            rows.push(ChildInput {
                child: child.id.clone(),
                task: task.to_owned(),
                relation,
                input,
            });
        }
    }
    rows
}

#[derive(Serialize)]
struct WatchView {
    #[serde(flatten)]
    row: Row,
    preset: Option<String>,
    provider: String,
    model: Option<String>,
    reasoning: Option<String>,
}

fn config_text(hub: &Hub, session: &str, id: &str) -> Option<String> {
    hub.current_config_value(session, id)?
        .as_str()
        .map(str::to_owned)
}

fn preset_for(state: &AppState, target: &SessionMeta) -> Option<String> {
    let package = state.provider_catalog.package(
        &target.provider,
        &target.provider_version,
        &target.provider_generation_digest,
    )?;
    package
        .manifest
        .configuration
        .presets
        .iter()
        .find(|preset| {
            !preset.values.is_empty()
                && preset.values.iter().all(|(id, expected)| {
                    state
                        .hub
                        .current_config_value(&target.id, id)
                        .as_ref()
                        .and_then(Value::as_str)
                        == Some(expected.as_str())
                })
        })
        .map(|preset| preset.name.clone())
}

pub(super) async fn read(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path(sender): Path<String>,
) -> Response {
    read_snapshot(
        &state.peer_watches,
        &state.hub,
        &authenticated.principal,
        &sender,
        |target| preset_for(&state, target),
        |child| call_approval_input(&state, child),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::AdminRole;
    use crate::core::{SessionOrigin, SessionRegistration};
    use crate::execution_environment::ExecutionBinding;

    fn watch(sender: &str, target: &str, owner: &str) -> Watch {
        Watch::new(
            sender.into(),
            Some(owner.into()),
            target.into(),
            "prompt:1".into(),
            false,
        )
    }

    #[test]
    fn peer_watch_registry_tracks_changes_and_removes_only_its_own_entry() {
        let registry = Registry::default();
        let watch = watch("sender", "target", "owner");
        assert!(!registry.has_open_watch_for_target("target"));
        let (key, token, _) = registry.add(&watch, &PromptProgress::Queued, None);
        assert!(registry.has_open_watch_for_target("target"));
        assert!(!registry.has_open_watch_for_target("sender"));
        assert_eq!(registry.without_open_watch_for_target("target", || 1), None);
        let snapshot = registry.snapshot("sender", Some("owner"));
        assert_eq!(snapshot.len(), 1);
        let queued = snapshot[0].observed.clone();
        assert!(queued.state == WatchState::Queued);
        assert!(!registry.update(&key, token, queued.clone(), None));
        assert!(registry.snapshot("other", Some("owner")).is_empty());
        assert!(registry.snapshot("sender", Some("new-owner")).is_empty());

        let running = Observation {
            state: WatchState::Running,
            attention: Some(Attention::Question),
            inputs: Vec::new(),
        };
        assert!(registry.update(&key, token, running.clone(), Some(Reminder::Question)));
        let row = &registry.snapshot("sender", Some("owner"))[0];
        assert!(row.observed == running);
        assert!(row.attention_since_ms.is_some());
        assert!(!registry.update(&key, token, running.clone(), None));
        assert_eq!(
            registry.snapshot("sender", Some("owner"))[0].attention_since_ms,
            row.attention_since_ms
        );
        let reminder = row.last_reminder.as_ref().unwrap();
        assert_eq!(reminder.kind, Reminder::Question);
        assert!(reminder.at_ms >= row.started_at_ms);
        let answered = Observation {
            attention: None,
            ..running
        };
        assert!(registry.update(&key, token, answered, None));
        assert!(
            registry.snapshot("sender", Some("owner"))[0]
                .attention_since_ms
                .is_none()
        );
        assert!(
            registry.snapshot("sender", Some("owner"))[0]
                .last_reminder
                .is_some()
        );

        let (_, replacement, _) = registry.add(&watch, &PromptProgress::Running, None);
        assert!(!registry.remove(&key, token));
        assert!(!registry.update(&key, token, queued, None));
        assert!(registry.remove(&key, replacement));
        assert!(registry.snapshot("sender", Some("owner")).is_empty());
        assert!(!registry.has_open_watch_for_target("target"));
        assert_eq!(
            registry.without_open_watch_for_target("target", || 1),
            Some(1)
        );
    }

    #[test]
    fn peer_watch_awaiting_projection_recovers_and_clears_with_registry_entries() {
        let hub = Hub::new();
        create(&hub, "sender", "owner", None);
        create(&hub, "first", "owner", None);
        create(&hub, "second", "owner", None);
        let first = watch("sender", "first", "owner");
        let second = watch("sender", "second", "owner");
        let registry = Registry::default();
        let current = || hub.session_info("sender").unwrap().meta.awaiting;
        assert!(current().is_none());
        let (first_key, first_token, _) =
            registry.add(&first, &PromptProgress::Running, Some("task-1".into()));
        let (second_key, second_token, _) = registry.add(&second, &PromptProgress::Queued, None);
        registry.publish(&hub, "sender");
        assert_eq!(current().unwrap().delegations, 2);
        assert_eq!(
            current().unwrap().oldest_started_at_ms,
            first.record.started_at_ms.min(second.record.started_at_ms) as u64
        );
        assert!(!current().unwrap().needs_owner);
        registry.update(
            &second_key,
            second_token,
            Observation {
                state: WatchState::Queued,
                attention: Some(Attention::Offline),
                inputs: Vec::new(),
            },
            None,
        );
        registry.publish(&hub, "sender");
        assert!(current().unwrap().needs_owner);
        registry.remove(&second_key, second_token);
        registry.publish(&hub, "sender");
        assert_eq!(current().unwrap().delegations, 1);
        assert!(!current().unwrap().needs_owner);
        registry.remove(&first_key, first_token);
        registry.publish(&hub, "sender");
        assert!(current().is_none());
    }

    fn create(hub: &Hub, id: &str, owner: &str, execution_binding: Option<ExecutionBinding>) {
        hub.create_session(SessionRegistration {
            id: id.into(),
            provider: "codex".into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: Default::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding,
            cwd: "/tmp".into(),
            title: String::new(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some(owner.into()),
            owner_username: None,
        });
    }

    fn automation_binding(id: &str) -> ExecutionBinding {
        let digest = format!("sha256:{}", "a".repeat(64));
        let binding = ExecutionBinding::from_record(json!({
            "schema": 1, "phase": "automation_run", "automation_id": "auto-1",
            "run_id": "run-1", "revision_id": "rev-1", "session_id": id,
            "execution_machine_id": "hawk", "runtime_machine_id": "hawk",
            "workspace_incarnation_id": "inc-1", "cwd": "/tmp", "profile": "read_only_v1",
            "provider_generation_digest": digest, "target_executor_digest": digest
        }));
        assert!(binding.automation_run().is_some());
        binding
    }

    fn permission(id: &str, tool_call: Value) -> Event {
        Event::PermissionRequest {
            request_id: id.into(),
            tool_call,
            options: json!([{"optionId":"yes","name":"Allow once","kind":"allow_once"}]),
        }
    }

    fn call_request(id: &str) -> crate::managed_calls::Request {
        serde_json::from_value(json!({
            "schema":1, "request_id":id, "purpose":"review",
            "instruction":"Review the change", "context":{"scope":"current-worktree"},
            "access":"read-only", "conversation":{"mode":"fresh"}
        }))
        .unwrap()
    }

    #[test]
    fn peer_watch_input_protocol_fixtures_match_contract() {
        let hub = Hub::new();
        create(&hub, "child", "owner", None);
        hub.set_status("child", Status::Busy, None);
        hub.push(
            "child",
            permission(
                "permission-1",
                json!({
                    "title":"Shell","rawInput":{"command":"test"}
                }),
            ),
        );
        hub.push("child", permission("question-1", json!({
            "title":"Choose a value",
            "_cowboy":{"elicitation":{"mode":"form","message":"Choose a value",
                "requestedSchema":{"type":"object","properties":{"answer":{"type":"string"}}}}}
        })));
        let mut inputs = hub.pending_attention_inputs("child");
        inputs.push(
            project_call_approval(
                "child",
                &json!({
                    "schema":1, "caller":"codex", "reason":"policy_denied",
                    "requests":1, "agents":["codex"], "ttl_ms":15000,
                    "request_ids":["apr-0123456789abcdef01234567"], "prompt_revision":1,
                    "items":[{"approval_request_id":"apr-0123456789abcdef01234567",
                        "agent":"codex","purpose":"review","summary":"Review the diff"}],
                }),
            )
            .unwrap(),
        );
        let fixtures: Vec<_> = inputs
            .into_iter()
            .map(|value| json!({"name":value["kind"],"value":value}))
            .collect();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/protocol/watch_inputs.json");
        let rendered = format!("{}\n", serde_json::to_string_pretty(&fixtures).unwrap());
        if std::env::var_os("COWBOY_UPDATE_CONTRACTS").is_some() {
            std::fs::write(&path, &rendered).unwrap();
        } else {
            assert_eq!(std::fs::read_to_string(&path).unwrap(), rendered);
        }
    }

    #[tokio::test]
    async fn ordinary_watched_sessions_keep_attention_without_delegated_inputs() {
        let fixture = super::super::tests::fixture().await;
        let state = &fixture.state;
        fixture.add("plain", "codex", false).await;
        state.hub.set_status("plain", Status::Busy, None);
        state
            .hub
            .push("plain", permission("p", json!({"title":"Shell"})));
        let observed =
            observe_executor(state, "plain", false).into_watch(WatchState::Running, false);
        assert!(observed.attention == Some(Attention::Approval));
        assert!(observed.inputs.is_empty());
    }

    #[tokio::test]
    async fn folded_child_inputs_include_all_relations_without_open_watches() {
        use crate::server::capability_exposure::test_support::OWNER_ID;

        let fixture = super::super::tests::fixture().await;
        let state = &fixture.state;
        let hub = &state.hub;
        for id in [
            "root",
            "delegated",
            "spawned",
            "forked",
            "trashed",
            "detached",
            "closing",
            "other",
        ] {
            create(
                hub,
                id,
                if id == "other" {
                    "other-owner"
                } else {
                    OWNER_ID
                },
                None,
            );
            hub.set_status(id, Status::Busy, None);
        }
        hub.set_setting(
            "delegation_task:delegated".into(),
            json!({"planner":"root","task_id":"t1"}),
        );
        hub.refresh_session_sidebar_meta("delegated");
        hub.set_setting("session_created_by:spawned".into(), json!("delegated"));
        hub.refresh_session_sidebar_meta("spawned");
        hub.rename_session("spawned", "Spawned task".into());
        hub.set_forked_from("forked", Some("spawned".into()));
        for id in ["trashed", "detached", "closing", "other"] {
            hub.set_forked_from(id, Some("root".into()));
        }
        hub.set_closing("closing", true);
        hub.set_status("trashed", Status::Running, None);
        hub.trash_items(
            &crate::session_folders::FolderActor {
                user_id: Some(OWNER_ID.into()),
                sees_all: false,
            },
            &[],
            &["trashed".into()],
            1,
        )
        .unwrap();
        assert!(hub.project_sidebar_detached("detached", true));
        for id in [
            "delegated",
            "forked",
            "detached",
            "closing",
            "other",
            "trashed",
        ] {
            hub.push(id, permission("p", json!({"title":"Shell"})));
        }
        hub.push("spawned", permission("q", json!({
            "title":"Where?", "_cowboy":{"elicitation":{
                "mode":"form","message":"Where?","requestedSchema":{"type":"object","properties":{}}
            }}
        })));
        let approvals = &state.managed_calls.approvals;
        let _ = approvals.refused(
            "spawned",
            &call_request("call-1"),
            "codex",
            "calls_disabled",
        );

        let principal = |id: &str, role| ProductPrincipal {
            user_id: id.into(),
            username: id.into(),
            role,
        };
        let owner = principal(OWNER_ID, AdminRole::Operator);
        let snapshot = |principal| {
            read_snapshot(
                &state.peer_watches,
                hub,
                principal,
                "root",
                |_| None,
                |child| call_approval_input(state, child),
            )
        };
        let read_body = |response: Response| async move {
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let bytes = axum::body::to_bytes(response.into_body(), 16384)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        let body = read_body(snapshot(&owner)).await;
        assert_eq!(body["watches"], json!([]));
        let rows = body["child_inputs"].as_array().unwrap();
        assert_eq!(rows.len(), 4, "{rows:?}");
        let delegated = rows.iter().find(|row| row["child"] == "delegated").unwrap();
        assert_eq!(delegated["task"], "t1");
        assert_eq!(delegated["relation"], "delegation");
        assert_eq!(delegated["input"]["kind"], "permission");
        assert_eq!(delegated["input"]["child"], "delegated");
        let spawned: Vec<_> = rows
            .iter()
            .filter(|row| row["child"] == "spawned")
            .collect();
        assert_eq!(spawned.len(), 2);
        assert!(
            spawned
                .iter()
                .all(|row| row["task"] == "Spawned task" && row["relation"] == "spawned")
        );
        assert_eq!(spawned[0]["input"]["kind"], "question");
        assert_eq!(spawned[1]["input"]["kind"], "call_approval");
        let forked = rows.iter().find(|row| row["child"] == "forked").unwrap();
        assert_eq!(forked["task"], "forked"); // title was empty
        assert_eq!(forked["relation"], "forked");
        assert_eq!(forked["input"]["kind"], "permission");

        // The Owner role's broad read grant does not include another user's
        // folded children; the existing watches field retains its old scope.
        let other_owner = principal("other-owner", AdminRole::Owner);
        assert_eq!(
            read_body(snapshot(&other_owner)).await["child_inputs"],
            json!([])
        );
        let other_operator = principal("other-owner", AdminRole::Operator);
        assert_eq!(snapshot(&other_operator).status(), StatusCode::NOT_FOUND);

        // Resolving a child-targeted call approval is visible in the root
        // immediately, even though no registration ever existed.
        let mut frames = hub.subscribe();
        let approval = &spawned[1]["input"];
        let resolved = crate::server::managed_calls::decide_approval(
            State(state.clone()),
            Extension(AuthenticatedProductRequest {
                principal: owner.clone(),
                caller: crate::prompt_origin::RequestCaller::Person,
                cookie_session: None,
                device_identity: None,
                permissions: None,
            }),
            Path("spawned".into()),
            Json(
                serde_json::from_value(json!({
                    "decision":"decline","presented":approval["request_ids"],
                    "prompt_revision":approval["prompt_revision"],
                }))
                .unwrap(),
            ),
        )
        .await;
        assert_eq!(resolved.status(), StatusCode::NO_CONTENT);
        assert!(std::iter::from_fn(|| frames.try_recv().ok()).any(|frame|
            matches!(frame.outbound(), crate::core::Outbound::PeerWatchesUpdated {session_id}
                if session_id == "root")));
        let updated = read_body(snapshot(&owner)).await;
        assert_eq!(updated["child_inputs"].as_array().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn watch_attention_refreshes_on_fanout_without_progress_polling() {
        use crate::server::capability_exposure::test_support::OWNER_ID;
        let fixture = super::super::tests::fixture().await;
        let state = &fixture.state;
        fixture.add("sender", "codex", false).await;
        fixture.add("target", "codex", false).await;
        state.hub.set_status("target", Status::Busy, None);
        state.hub.set_setting(
            "delegation_task:target".into(),
            json!({"planner":"sender","task_id":"t"}),
        );
        let watch = watch("sender", "target", OWNER_ID);
        let reg = Registration::new(state.clone(), reserve().unwrap().unwrap(), &watch);
        let observer = reg.refresh_attention();
        tokio::pin!(observer);
        assert!(futures::poll!(&mut observer).is_pending());
        state
            .hub
            .push("target", permission("p", json!({"title":"Shell"})));
        let principal = ProductPrincipal {
            user_id: OWNER_ID.into(),
            username: "owner".into(),
            role: AdminRole::Owner,
        };
        let response = read_snapshot(
            &state.peer_watches,
            &state.hub,
            &principal,
            "sender",
            |_| None,
            |child| call_approval_input(state, child),
        );
        let bytes = axum::body::to_bytes(response.into_body(), 16384)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["watches"][0]["inputs"][0]["request_id"], "p");
        assert!(futures::poll!(&mut observer).is_pending());
        assert_eq!(
            state
                .hub
                .session_info("sender")
                .unwrap()
                .meta
                .awaiting
                .unwrap()
                .inputs,
            1
        );
        state.hub.push(
            "target",
            Event::PermissionResolved {
                request_id: "p".into(),
                option_id: None,
            },
        );
        assert!(futures::poll!(&mut observer).is_pending());
        assert_eq!(
            state
                .hub
                .session_info("sender")
                .unwrap()
                .meta
                .awaiting
                .unwrap()
                .inputs,
            0
        );
        let approvals = &state.managed_calls.approvals;
        let _ = approvals.refused("target", &call_request("call-1"), "codex", "calls_disabled");
        state
            .hub
            .broadcast_call_approval("target", approvals.view("target", "codex"));
        assert!(futures::poll!(&mut observer).is_pending());
        assert_eq!(
            state
                .hub
                .session_info("sender")
                .unwrap()
                .meta
                .awaiting
                .unwrap()
                .inputs,
            1
        );
    }

    #[tokio::test]
    async fn delegated_watch_inputs_update_and_invalidate_the_parent_live() {
        use crate::server::capability_exposure::test_support::OWNER_ID;
        let fixture = super::super::tests::fixture().await;
        let state = &fixture.state;
        let hub = &state.hub;
        fixture.add("sender", "codex", false).await;
        fixture.add("target", "codex", false).await;
        hub.set_status("target", Status::Busy, None);
        hub.set_setting(
            format!(
                "{}target",
                crate::core::settings_keys::DELEGATION_TASK_PREFIX
            ),
            json!({"planner":"sender","task_id":"t1"}),
        );
        let watch = watch("sender", "target", OWNER_ID);
        let reg = Registration::new(state.clone(), reserve().unwrap().unwrap(), &watch);
        let mut frames = hub.subscribe();
        let mut observe = |count, changed| {
            while frames.try_recv().is_ok() {}
            // The poll uses this exact observation and registration, without
            // adding events to or starting a turn of the sender.
            reg.observe(
                observe_executor(state, "target", false).into_watch(WatchState::Running, false),
                None,
            );
            let rows = state.peer_watches.snapshot("sender", Some(OWNER_ID));
            assert_eq!(rows[0].observed.inputs.len(), count);
            let awaiting = hub.session_info("sender").unwrap().meta.awaiting.unwrap();
            assert_eq!(awaiting.inputs as usize, count);
            assert_eq!(awaiting.needs_owner, count != 0);
            let mut updates = 0;
            while let Ok(frame) = frames.try_recv() {
                if matches!(frame.outbound(), crate::core::Outbound::PeerWatchesUpdated { session_id } if session_id == "sender")
                {
                    updates += 1;
                }
            }
            assert_eq!(updates, usize::from(changed));
            rows[0].observed.inputs.clone()
        };
        hub.push(
            "target",
            permission("p1", json!({"title":"Shell","rawInput":{"command":"test"}})),
        );
        let inputs = observe(1, true);
        assert_eq!(inputs[0]["summary"], "Shell\ncommand: test");
        assert_eq!(inputs[0]["options"][0]["id"], "yes");
        hub.push("target", permission("p2", json!({"title":"Write"})));
        observe(2, true); // same attention, another request
        let question = json!({"mode":"form", "message":"Where?", "requestedSchema":{"type":"object","properties":{}}});
        hub.push(
            "target",
            permission(
                "q",
                json!({"title":"Where?","_cowboy":{"elicitation":question}}),
            ),
        );
        let inputs = observe(3, true);
        assert_eq!(inputs[2]["kind"], "question");
        assert_eq!(inputs[2]["elicitation"], question);

        let approvals = &state.managed_calls.approvals;
        let _ = approvals.refused("target", &call_request("call-1"), "codex", "calls_disabled");
        let inputs = observe(4, true);
        let call = &inputs[3];
        let view = approvals.view("target", "codex").unwrap();
        for field in ["request_ids", "prompt_revision", "reason", "items"] {
            assert_eq!(call[field], view[field]);
        }
        assert_eq!(call["kind"], "call_approval");
        assert_eq!(call["request_id"], view["request_ids"][0]);
        let _ = approvals.refused("target", &call_request("call-2"), "codex", "calls_disabled");
        let replaced = observe(4, true);
        assert_eq!(replaced[3]["request_ids"].as_array().unwrap().len(), 2);
        observe(4, false); // ttl drift alone must not invalidate the view

        for (id, option_id, count) in [("p1", Some("yes"), 3), ("p2", None, 2)] {
            hub.push(
                "target",
                Event::PermissionResolved {
                    request_id: id.into(),
                    option_id: option_id.map(str::to_owned),
                },
            );
            observe(count, true);
        }
        // Answer the exact presented approval through the existing child
        // endpoint; there is no parent-side decision or new authority.
        let response = crate::server::managed_calls::decide_approval(
            State(state.clone()),
            Extension(AuthenticatedProductRequest {
                principal: ProductPrincipal {
                    user_id: OWNER_ID.into(),
                    username: "owner".into(),
                    role: AdminRole::Owner,
                },
                caller: crate::prompt_origin::RequestCaller::Person,
                cookie_session: None,
                device_identity: None,
                permissions: None,
            }),
            Path("target".into()),
            Json(
                serde_json::from_value(json!({
                    "decision":"decline",
                    "presented":replaced[3]["request_ids"],
                    "prompt_revision":replaced[3]["prompt_revision"],
                }))
                .unwrap(),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        observe(1, true);
        hub.push(
            "target",
            Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None,
            },
        );
        observe(0, true);
        hub.push("target", permission("last", json!({"title":"Shell"})));
        observe(1, true);
        hub.set_status("target", Status::Exited, None);
        observe(0, true);
        reg.hide();
        assert!(hub.session_info("sender").unwrap().meta.awaiting.is_none());
        assert!(
            hub.queue_and_drafts("sender", |_| true)
                .unwrap()
                .0
                .is_empty()
        );
    }

    #[test]
    fn delegated_watch_inputs_are_counted_once_per_visible_child_request() {
        let registry = Registry::default();
        let hub = Hub::new();
        create(&hub, "sender", "owner", None);
        create(&hub, "first", "owner", None);
        create(&hub, "second", "owner", None);
        create(&hub, "other", "other", None);
        for (child, prompt) in [
            ("first", "initial"),
            ("first", "followup"),
            ("second", "initial"),
            ("other", "initial"),
        ] {
            let mut watch = watch("sender", child, "owner");
            watch.record.prompt = prompt.into();
            let (key, token, _) = registry.add(&watch, &PromptProgress::Running, None);
            registry.update(
                &key,
                token,
                Observation {
                    state: WatchState::Running,
                    attention: Some(Attention::Approval),
                    inputs: vec![json!({"child":child,"kind":"permission","request_id":"same"})],
                },
                None,
            );
        }
        registry.publish(&hub, "sender");
        let summary = hub.session_info("sender").unwrap().meta.awaiting.unwrap();
        assert_eq!(summary.delegations, 4, "existing watch count unchanged");
        assert_eq!(
            summary.inputs, 2,
            "not duplicated by another watch or another owner"
        );
    }

    #[tokio::test]
    async fn peer_watch_read_authorizes_sender_and_each_target() {
        let registry = Registry::default();
        let hub = Hub::new();
        create(&hub, "planner", "alice", None);
        create(&hub, "executor", "alice", None);
        hub.set_config_preference("executor", "model".into(), json!("sol-6-2"))
            .unwrap();
        hub.set_config_preference("executor", "reasoning_effort".into(), json!("max"))
            .unwrap();
        create(&hub, "other", "bob", None);
        create(
            &hub,
            "automation",
            "alice",
            Some(automation_binding("automation")),
        );
        for target in ["executor", "automation", "other", "gone"] {
            let (key, token, _) = registry.add(
                &watch("planner", target, "alice"),
                &PromptProgress::Queued,
                None,
            );
            registry.update(&key, token, Observation {
                state: WatchState::Queued,
                attention: Some(Attention::Approval),
                inputs: vec![json!({"child":target,"kind":"permission","request_id":target,"title":target,
                    "summary":"Shell", "options":[]})],
            }, None);
        }
        let principal = |id: &str, role| ProductPrincipal {
            user_id: id.into(),
            username: id.into(),
            role,
        };
        let reader = principal("bob", AdminRole::Viewer);
        let owner = principal("bob", AdminRole::Owner);
        let read =
            |principal| read_snapshot(&registry, &hub, principal, "planner", |_| None, |_| None);
        assert_eq!(read(&reader).status(), StatusCode::NOT_FOUND);
        let response = read(&owner);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        let watches = body["watches"].as_array().unwrap();
        assert_eq!(body["child_inputs"], json!([]));
        assert_eq!(watches.len(), 1);
        assert_eq!(watches[0]["target"], "executor");
        assert_eq!(watches[0]["state"], "queued");
        assert_eq!(
            watches[0]["provider"],
            hub.session_info("executor").unwrap().meta.provider
        );
        assert_eq!(watches[0]["model"], "sol-6-2");
        assert_eq!(watches[0]["reasoning"], "max");
        assert_eq!(watches[0]["inputs"], json!([]));

        // Even an owner-role principal cannot redirect a notification into
        // another owner's watch or into a hidden automation session.
        for target in ["executor", "other", "automation"] {
            hub.set_setting(
                format!(
                    "{}{target}",
                    crate::core::settings_keys::DELEGATION_TASK_PREFIX
                ),
                json!({"planner":"planner","task_id":"1"}),
            );
        }
        assert!(registry.input_parent(&hub, &owner, "executor").is_none());
        assert!(registry.input_parent(&hub, &owner, "other").is_none());
        assert!(registry.input_parent(&hub, &owner, "automation").is_none());
        let alice = principal("alice", AdminRole::Operator);
        assert_eq!(
            registry.input_parent(&hub, &alice, "executor").as_deref(),
            Some("planner")
        );

        use crate::server::client_ws::{fanout_sends_shared_frame, project_outbound};
        let update = |id: &str| crate::core::Outbound::PeerWatchesUpdated {
            session_id: id.into(),
        };
        assert!(!fanout_sends_shared_frame(&owner, &update("automation")));
        assert!(
            project_outbound(&hub, &owner, &Default::default(), update("automation")).is_none()
        );
        assert!(project_outbound(&hub, &reader, &Default::default(), update("planner")).is_none());
        assert!(project_outbound(&hub, &owner, &Default::default(), update("planner")).is_some());
    }
}
