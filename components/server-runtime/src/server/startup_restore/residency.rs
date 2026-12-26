use super::{Hub, RestoredSession, Store};
use crate::core::{ColdRestoreProjection, SessionMark, settings_keys as keys};
use crate::store::session_marks::LeftOut;
use crate::store::{RestoreIndexRow, StartupSession, holds_session};
use anyhow::Context as _;
use std::collections::{HashMap, HashSet};

const RECOVERY_SETTING_PREFIXES: &[&str] = &[
    keys::SESSION_RESOURCE_WAIT_PREFIX,
    keys::SESSION_DELIVERY_HOLD_PREFIX,
    keys::SESSION_STEER_RESERVATIONS_PREFIX,
    keys::SESSION_CANCELLED_PROMPTS_PREFIX,
    keys::SESSION_PENDING_UNDELIVERED_NOTICES_PREFIX,
    keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
    keys::SESSION_STARTUP_CLEANUP_PREFIX,
];

fn nonempty(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null | serde_json::Value::Bool(false) => false,
        serde_json::Value::Array(rows) => !rows.is_empty(),
        serde_json::Value::Object(rows) => !rows.is_empty(),
        _ => true,
    }
}

fn add_setting_pins(hub: &Hub, pins: &mut HashSet<String>) {
    for (key, value) in hub.settings_snapshot() {
        if !nonempty(&value) {
            continue;
        }
        if let Some(id) = RECOVERY_SETTING_PREFIXES
            .iter()
            .find_map(|prefix| key.strip_prefix(prefix))
        {
            // After a restore every session has one of these, and nothing runs in it.
            if value
                .as_str()
                .is_some_and(crate::store::session_marks::delivery_hold::is_restore_hold)
            {
                continue;
            }
            pins.insert(id.to_owned());
        }
        // A bounded replay receipt is historical evidence, not active work.
        if let Some(id) = key.strip_prefix(keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX)
            && !crate::store::in_flight_prompts::parse_persisted_in_flight_state(Some(&value))
                .prompts
                .is_empty()
        {
            pins.insert(id.to_owned());
        }
        if let Some(id) = key.strip_prefix(keys::SESSION_SOL_DELEGATION_DELIVERY_PREFIX)
            && value.get("claimed").is_some_and(nonempty)
        {
            pins.insert(id.to_owned());
        }
        if let Some(id) = key.strip_prefix(keys::SESSION_CONTEXT_PREFIX)
            && matches!(
                value
                    .pointer("/delivery/state")
                    .and_then(serde_json::Value::as_str),
                Some("preparing" | "unknown")
            )
        {
            pins.insert(id.to_owned());
            if let Some(target) = value
                .pointer("/delivery/session_id")
                .and_then(serde_json::Value::as_str)
            {
                pins.insert(target.to_owned());
            }
        }
        if let Some(id) = key.strip_prefix(keys::SESSION_FORK_PREFIX)
            && matches!(
                value.get("state").and_then(serde_json::Value::as_str),
                Some("pending" | "staging")
            )
        {
            pins.insert(id.to_owned());
            if let Some(source) = value
                .get("source_session_id")
                .and_then(serde_json::Value::as_str)
            {
                pins.insert(source.to_owned());
            }
        }
    }
}

/// The sessions whose rows in the main Store may be old, with their marks.
pub(super) async fn left_out_sessions(store: &Store) -> anyhow::Result<HashMap<String, LeftOut>> {
    let left_out = store.left_out_sessions().await;
    let left_out = left_out.context("listing the sessions that moved to an actor")?;
    Ok(left_out.into_iter().collect())
}

/// The sessions whose actors this Controller runs come back with the others,
/// but without a queue, and wait for their actors.
pub(super) fn await_actors(store: &Store, hub: &Hub, left_out: &mut HashMap<String, LeftOut>) {
    left_out.retain(|id, out| {
        let runs = store.is_run_by_actor(out);
        if runs {
            hub.await_actor(id);
        }
        !runs
    });
}

fn mark(out: LeftOut) -> SessionMark {
    match out {
        LeftOut::Moved { .. } => SessionMark::Moved,
        LeftOut::Unavailable(reason) => SessionMark::Unavailable(reason),
    }
}

/// Lists do not show these. A session that is restored learns it later.
fn is_orchestrated_child(hub: &Hub, id: &str) -> bool {
    let mut identities = [
        keys::SESSION_SUBAGENT_PARENT_PREFIX,
        keys::SESSION_SWARM_IDENTITY_PREFIX,
        keys::SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX,
    ]
    .into_iter();
    identities.any(|prefix| {
        hub.setting(&format!("{prefix}{id}"))
            .as_ref()
            .is_some_and(nonempty)
    })
}

/// Read every session but those in `left_out`. The Hub only learns that these
/// are not here.
pub(super) async fn load_restored_sessions(
    store: &Store,
    hub: &Hub,
    left_out: HashMap<String, LeftOut>,
) -> anyhow::Result<(Vec<RestoredSession>, HashMap<String, ColdRestoreProjection>)> {
    let mut pins = store
        .load_restore_recovery_pins()
        .await
        .context("loading durable session recovery pins")?;
    add_setting_pins(hub, &mut pins);
    super::super::startup_phases::done("recovery_pins");
    // Before the positions are read.
    let behind = super::super::moved_rows::catch_up(store)
        .await
        .context("applying the last rows of moved sessions")?;
    super::super::startup_phases::done("transcript_catch_up");
    let (loaded, old) = store
        .load_startup_beside(&pins, &left_out.keys().cloned().collect())
        .await
        .context("loading persisted session index and live tails")?;
    let index = loaded.iter().map(|row| &row.index).chain(&old);
    for row in index.clone().filter(|row| row.behavior_unreadable) {
        report_unreadable_behavior(store, &row.meta).await;
    }
    for row in index.filter(|row| !row.unreadable.is_empty()) {
        let moved = matches!(left_out.get(&row.meta.id), Some(LeftOut::Moved { .. }));
        let columns = missing(row, moved || hub.is_actor_session(&row.meta.id));
        report_unreadable_columns(store, &row.meta.id, columns).await;
    }
    let loaded = leave_out_unreadable(hub, loaded);
    let mut old: HashMap<_, _> = old
        .into_iter()
        .map(|row| row.meta)
        .filter(|meta| !is_orchestrated_child(hub, &meta.id))
        .map(|mut meta| {
            hub.hydrate_session_sidebar_meta(&mut meta);
            (meta.id.clone(), meta)
        })
        .collect();
    for (id, out) in left_out {
        hub.leave_out(&id, old.remove(&id), mark(out));
    }
    let mut cold = HashMap::new();
    let restored = loaded
        .into_iter()
        .map(|mut row| {
            if behind.contains(&row.index.meta.id) {
                // Hold it: the main Store does not know its last events yet.
                row.index.unavailable = Some("its last rows are not applied".to_owned());
                row.tail = None;
            }
            let mut ls = row.index;
            if hub.every_session_held().is_some() {
                hub.show_held(&ls.meta.id);
            }
            if hub.is_actor_session(&ls.meta.id) {
                // The actor has the current ones.
                ls.queue.clear();
                ls.drafts.clear();
                ls.config_preferences = serde_json::json!({});
            }
            if let Some(error) = &ls.unavailable {
                tracing::error!(session = %ls.meta.id, %error, "session history unavailable; the session is held");
            }
            if row.tail.is_none() {
                let checkpoint = hub
                    .setting(&format!(
                        "{}{}",
                        keys::SESSION_STARTUP_HISTORY_PREFIX,
                        ls.meta.id
                    ))
                    .and_then(|value| value.as_u64());
                cold.insert(
                    ls.meta.id.clone(),
                    ColdRestoreProjection {
                        context_has_user_message: ls.context_has_user_message(),
                        startup_history_only: ls.startup_history_only(checkpoint),
                        awaiting_provider_recovery: ls.awaiting_provider_recovery,
                        history_unavailable: ls.unavailable.is_some(),
                    },
                );
            }
            let mut meta = ls.meta;
            hub.hydrate_session_sidebar_meta(&mut meta);
            let (log, reached_start) = match row.tail {
                Some(tail) => (tail.events, tail.reached_start),
                None => (Vec::new(), ls.event_count == 0),
            };
            RestoredSession {
                meta,
                log,
                event_count: ls.event_count,
                reached_start,
                next_seq: ls.next_seq,
                queue: ls.queue,
                drafts: ls.drafts,
                config_options: ls.config_options,
                config_preferences: ls.config_preferences,
                mobile_review_state: ls.mobile_review_state,
                folder_id: ls.folder_id,
                last_event_at_ms: ls.last_event_at_ms,
            }
        })
        .collect();
    Ok((restored, cold))
}

/// What the actor of a session has instead of its row in the main Store.
const OF_THE_ACTOR: [&str; 3] = ["queue", "drafts", "config_preferences"];

/// The columns of this row that nobody can read and that somebody needs.
fn missing(row: &RestoreIndexRow, actor: bool) -> Vec<&'static str> {
    let missing = row.unreadable.iter().copied();
    let missing = missing.filter(|column| !(actor && OF_THE_ACTOR.contains(column)));
    missing.collect()
}

/// A session that cannot be read stays as it is stored. It is shown, but sends
/// nothing and takes nothing.
fn leave_out_unreadable(hub: &Hub, loaded: Vec<StartupSession>) -> Vec<StartupSession> {
    let left = |row: &StartupSession| {
        let missing = missing(&row.index, hub.is_actor_session(&row.index.meta.id));
        let held: Vec<_> = missing.into_iter().filter(|it| holds_session(it)).collect();
        if held.is_empty() {
            return true;
        }
        let mut meta = row.index.meta.clone();
        // Its actor finds no session in the Hub then, and does not begin.
        hub.forget_birth(&meta.id);
        let shown = !is_orchestrated_child(hub, &meta.id);
        hub.hydrate_session_sidebar_meta(&mut meta);
        let reason = format!("what is stored of it cannot be read: {}", held.join(", "));
        let id = meta.id.clone();
        hub.leave_out(&id, shown.then_some(meta), SessionMark::Unavailable(reason));
        false
    };
    loaded.into_iter().filter(left).collect()
}

/// There is one incident for the session, however often the Controller starts.
/// It names the columns and has nothing of what they contain.
async fn report_unreadable_columns(store: &Store, session: &str, columns: Vec<&'static str>) {
    if columns.is_empty() {
        return;
    }
    tracing::error!(%session, ?columns, "what is stored of a session cannot be read");
    let now = chrono::Utc::now().timestamp_millis();
    let incident = crate::store::RuntimeIncidentWrite {
        id: format!("unreadable-session:{session}"),
        occurred_at_ms: now,
        source: "controller".to_owned(),
        classification: "session_row_unreadable".to_owned(),
        severity: "error".to_owned(),
        state: "failed".to_owned(),
        summary: "This release cannot read a part of what is stored of the session".to_owned(),
        fingerprint: "session_row_unreadable".to_owned(),
        session_id: Some(session.to_owned()),
        client_id: None,
        machine_id: None,
        trace_id: None,
        build: Some(env!("CARGO_PKG_VERSION").to_owned()),
        evidence_start_ms: now,
        evidence_end_ms: now,
        detail: serde_json::json!({ "source": "startup", "columns": columns }),
    };
    if let Err(error) = store.note_runtime_incident(&incident).await {
        tracing::error!(%session, %error, "an unreadable session was not reported");
    }
}

/// The session stays as it is until a release reads its Provider behavior.
/// There is one incident for it, however often the Controller starts.
async fn report_unreadable_behavior(store: &Store, meta: &crate::core::SessionMeta) {
    let now = chrono::Utc::now().timestamp_millis();
    let incident = crate::store::RuntimeIncidentWrite {
        id: format!("unreadable-behavior:{}", meta.id),
        occurred_at_ms: now,
        source: "controller".to_owned(),
        classification: "provider_behavior_unreadable".to_owned(),
        severity: "error".to_owned(),
        state: "failed".to_owned(),
        summary: "This release cannot read the stored Provider behavior of the session".to_owned(),
        fingerprint: "provider_behavior_unreadable".to_owned(),
        session_id: Some(meta.id.clone()),
        client_id: None,
        machine_id: None,
        trace_id: None,
        build: Some(env!("CARGO_PKG_VERSION").to_owned()),
        evidence_start_ms: now,
        evidence_end_ms: now,
        detail: serde_json::json!({ "source": "startup" }),
    };
    if let Err(error) = store.note_runtime_incident(&incident).await {
        tracing::error!(session = %meta.id, %error, "an unreadable Provider behavior was not reported");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Envelope, Event, Status};

    #[test]
    fn settled_receipts_do_not_pin_historical_sessions() {
        use serde_json::json;
        let hub = Hub::new();
        let entries = [
            (
                keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX,
                "historical",
                json!({"prompts":[],"seen_receipts":["receipt"]}),
            ),
            (
                keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX,
                "live",
                json!({"prompts":[{"command_id":"c","prompt":{}}],"seen_receipts":[]}),
            ),
            (
                keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX,
                "legacy-live",
                json!([{"command_id":"c","prompt":{}}]),
            ),
            (
                keys::SESSION_SOL_DELEGATION_DELIVERY_PREFIX,
                "settled",
                json!({"delivered":true,"epoch":1,"claimed":null}),
            ),
            (
                keys::SESSION_SOL_DELEGATION_DELIVERY_PREFIX,
                "in-flight",
                json!({"delivered":false,"epoch":1,"claimed":{"cmid":"c","target":true,"text":"x"}}),
            ),
        ];
        hub.load_settings(
            entries
                .into_iter()
                .map(|(prefix, id, value)| (format!("{prefix}{id}"), value))
                .collect(),
        );
        let mut pinned = HashSet::new();
        add_setting_pins(&hub, &mut pinned);
        assert_eq!(
            pinned,
            HashSet::from(["live", "legacy-live", "in-flight"].map(str::to_owned))
        );
    }

    #[tokio::test]
    async fn legacy_bootstrap_reads_cold_history_without_resident_sweep() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let mut events = Vec::new();
        let mut highwaters = HashMap::new();
        for index in 0..64 {
            let id = format!("cold-{index}");
            let mut meta = crate::store::fixtures::session(&id);
            meta.status = Status::Exited;
            store.insert_session(&meta).await.unwrap();
            events.push(Envelope { session_id: id.clone(), seq: 0, cmid: None,
                event: Event::Update { update: serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":id}}) } });
            highwaters.insert(id, 1);
        }
        store
            .upsert_event_batch(&events, &highwaters)
            .await
            .unwrap();
        let hub = Hub::new();
        super::super::restore_hub_from_store(&store, &hub)
            .await
            .unwrap();
        for event in &events {
            let messages = crate::server::client_ws::legacy_bootstrap::legacy_session_bootstrap(
                &hub,
                &event.session_id,
            )
            .await
            .unwrap();
            assert!(
                matches!(&messages[0], crate::core::Outbound::Snapshot { events, reached_start: true, .. } if events.len() == 1 && events[0].seq == event.seq && events[0].session_id == event.session_id)
            );
            assert!(hub.session_is_cold(&event.session_id));
        }
        assert_eq!(hub.hydration_count(), 0);
        assert!(
            hub.residency_prometheus()
                .contains("cowboy_hub_compatibility_snapshot_reads_total 64")
        );
        let id = &events[0].session_id;
        let expected =
            crate::server::client_ws::legacy_bootstrap::legacy_session_bootstrap(&hub, id)
                .await
                .unwrap();
        assert!(hub.ensure_resident(id, "test").await.unwrap());
        assert_eq!(
            serde_json::to_value(expected).unwrap(),
            serde_json::to_value(crate::server::focused_session_bootstrap(&hub, id).unwrap())
                .unwrap()
        );
        assert!(
            hub.residency_prometheus()
                .contains("cowboy_hub_hydrations_total{reason=\"test\"} 1")
        );
    }

    /// After a restore every session has a hold, and none of them is loaded for it.
    #[tokio::test]
    async fn delivery_a5_held_sessions_stay_cold_at_a_start() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let mut events = Vec::new();
        let mut highwaters = HashMap::new();
        for index in 0..64 {
            let id = format!("cold-{index}");
            let mut meta = crate::store::fixtures::session(&id);
            meta.status = Status::Exited;
            store.insert_session(&meta).await.unwrap();
            events.push(Envelope { session_id: id.clone(), seq: 0, cmid: None,
                event: Event::Update { update: serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":id}}) } });
            let key = format!("{}{id}", keys::SESSION_DELIVERY_HOLD_PREFIX);
            // The message of the last one may have arrived, as before.
            let hold = if index == 63 {
                "interrupt"
            } else {
                "restore:1"
            };
            let hold = serde_json::json!(hold);
            store.put_setting(&key, &hold).await.unwrap();
            highwaters.insert(id, 1);
        }
        store
            .upsert_event_batch(&events, &highwaters)
            .await
            .unwrap();
        let hub = Hub::new();
        super::super::restore_hub_from_store(&store, &hub)
            .await
            .unwrap();
        for index in 0..64 {
            let id = format!("cold-{index}");
            assert_eq!(hub.session_is_cold(&id), index != 63, "{id}");
            assert!(hub.delivery_hold(&id).is_some(), "{id}");
        }
        // Somebody looks at one and releases it, whether it was loaded or not.
        hub.end_restore_hold("cold-0", None);
        assert_eq!(hub.delivery_hold("cold-0"), None);
        assert!(hub.waits_for_person("cold-0"));
    }

    #[tokio::test]
    async fn startup_cold_shell_hydrates_same_snapshot_as_eager_restore() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let mut events = Vec::new();
        let mut highwaters = std::collections::HashMap::new();
        for (id, status) in [
            ("cold", Status::Exited),
            ("live", Status::Busy),
            ("wake", Status::Exited),
        ] {
            let mut meta = crate::store::fixtures::session(id);
            meta.status = status;
            meta.agent_session_id = Some(format!("native-{id}"));
            store.insert_session(&meta).await.unwrap();
            store
                .update_agent_session_id(id, meta.agent_session_id.as_deref())
                .await
                .unwrap();
            events.push(Envelope {
                session_id: id.to_owned(),
                seq: 0,
                cmid: None,
                event: Event::Update {
                    update: serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":id}}),
                }
            });
            highwaters.insert(id.to_owned(), 1);
        }
        store
            .upsert_event_batch(&events, &highwaters)
            .await
            .unwrap();
        store.upsert_wakeup("wake", i64::MAX, "wake").await.unwrap();
        let hub = Hub::new();
        super::super::restore_hub_from_store(&store, &hub)
            .await
            .unwrap();
        assert_eq!(hub.session_list().len(), 3);
        assert_eq!(hub.session_info("cold").unwrap().event_count, 1);
        assert!(hub.snapshot("cold").is_none());
        assert!(hub.snapshot("live").is_some());
        assert!(hub.snapshot("wake").is_some());
        assert!(hub.ensure_resident("cold", "test").await.unwrap());
        let (snapshot, reached_start) = hub.snapshot("cold").unwrap();
        assert!(reached_start);
        assert_eq!(
            serde_json::to_value(snapshot).unwrap(),
            serde_json::to_value(vec![events[0].clone()]).unwrap()
        );
    }
}
