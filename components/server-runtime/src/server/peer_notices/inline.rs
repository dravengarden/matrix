//! The in-call window borrows a running watch. After an inline reply the
//! watch keeps a durable fallback until the planner advances its turn.
use super::*;
use crate::core::{Event, Outbound};
use tokio::sync::{broadcast, oneshot};

type Events = broadcast::Receiver<Arc<crate::core::FanoutFrame>>;

#[derive(Default)]
pub struct Wait {
    operation: String,
    limit: Option<u64>,
    ms: u64,
    response: Option<oneshot::Receiver<Response>>,
    deadline: Option<DeadlineClock>,
    parent_start: Option<u64>,
    caller: Option<Arc<oneshot::Sender<()>>>,
    delegation_reservation: Option<super::super::sol_delegation::gate::Reservation>,
}

impl Wait {
    pub fn new(
        name: &str,
        input: &Value,
        (negotiated, limit): (u64, u64),
        operation: &str,
    ) -> Self {
        if !matches!(name, "sessions.create" | "queue.submit") || input["notify"] != true {
            return Self::default();
        }
        let Some(requested) = input["wait_ms_before_async"].as_u64() else {
            return Self::default();
        };
        Self {
            operation: operation.to_owned(),
            limit: Some(limit),
            ms: requested.min(negotiated).min(limit),
            response: None,
            deadline: None,
            parent_start: None,
            caller: None,
            delegation_reservation: None,
        }
    }

    /// The admitted creator owns this slot until registration or failure;
    /// it is independent of the caller's optional inline wait window.
    pub fn set_delegation_reservation(
        &mut self,
        reservation: Option<super::super::sol_delegation::gate::Reservation>,
    ) {
        self.delegation_reservation = reservation;
    }

    pub(super) fn take_delegation_reservation(
        &mut self,
    ) -> Option<super::super::sol_delegation::gate::Reservation> {
        self.delegation_reservation.take()
    }

    pub fn active(&self) -> bool {
        self.ms > 0
    }

    /// A detached effect can still commit its ordinary receipt, but cannot
    /// claim the result was returned in the original response.
    pub fn observe_caller(&mut self) -> oneshot::Receiver<()> {
        let (caller, response) = oneshot::channel();
        self.caller = Some(Arc::new(caller));
        response
    }

    pub fn observe_parent(&mut self, hub: &Hub, sender: &str) {
        if self.active() {
            self.parent_start = hub.next_event_seq(sender);
        }
    }

    pub fn anchor(&mut self, admitted_at: DeadlineClock, reply_deadline: DeadlineClock) {
        let reserve = Duration::from_secs(3);
        self.deadline =
            Some((admitted_at + Duration::from_millis(self.ms)).min(reply_deadline - reserve));
    }

    pub fn caller_open(&self) -> bool {
        self.caller
            .as_ref()
            .is_none_or(|caller| !caller.is_closed())
    }

    pub(super) fn start(&mut self, receipt: &mut Value) -> Option<Window> {
        let now = DeadlineClock::now();
        let deadline = self.deadline.unwrap_or(now);
        let remaining_ms =
            u64::try_from(deadline.saturating_duration_since(now).as_millis()).unwrap_or_default();
        let waited_ms = if self.caller_open() {
            self.ms.min(remaining_ms)
        } else {
            0
        };
        if let Some(limit) = self.limit {
            receipt["waited_ms"] = json!(waited_ms);
            receipt["wait_limit_ms"] = json!(limit);
        }
        if waited_ms == 0 {
            return None;
        }
        let (reply, response) = oneshot::channel();
        self.response = Some(response);
        Some(Window {
            operation: std::mem::take(&mut self.operation),
            deadline,
            reply,
            reminders: Vec::new(),
            parent_start: self.parent_start,
            first_poll: true,
            caller: self.caller.clone(),
        })
    }

    pub async fn finish(&mut self, receipt: &mut Value) {
        let (Some(response), Some(deadline)) = (self.response.take(), self.deadline) else {
            return;
        };
        // Give the polling task time to return expiry reminders. The caller's
        // receipt never waits for a completion snapshot beyond this reserve.
        if let Ok(Ok(response)) =
            tokio::time::timeout_at(deadline + Duration::from_millis(100), response).await
            && self.caller_open()
        {
            response.apply(receipt);
        }
    }
}

pub(super) struct Response {
    result: Option<Value>,
    reminders: Vec<String>,
}

impl Response {
    pub(super) fn apply(self, receipt: &mut Value) {
        if let Some(result) = self.result {
            // Creation's asynchronous result still carries the handler body.
            // Preserve that body on the inline response under its own key.
            if let Some(created) = receipt.get("result") {
                receipt["created"] = created.clone();
            }
            receipt["next"] = result
                .get("next")
                .cloned()
                .unwrap_or_else(|| json!("Read the result in this receipt."));
            receipt["result"] = result;
            receipt["notify"] = json!("delivered_inline");
        }
        if !self.reminders.is_empty() {
            receipt["reminders"] = json!(self.reminders);
        }
    }
}

pub(super) struct Window {
    operation: String,
    deadline: DeadlineClock,
    reply: oneshot::Sender<Response>,
    reminders: Vec<String>,
    parent_start: Option<u64>,
    first_poll: bool,
    caller: Option<Arc<oneshot::Sender<()>>>,
}

pub(super) struct Delivery<'a> {
    pub(super) hub: &'a Hub,
    pub(super) store: Option<&'a Store>,
    pub(super) registry: &'a Registry,
    pub(super) shutdown: &'a tokio::sync::watch::Receiver<bool>,
}

impl Window {
    pub(super) fn remind(&mut self, text: String) {
        self.reminders.push(text);
    }

    pub(super) async fn finish(
        self,
        delivery: Delivery<'_>,
        watch: &Watch,
        terminal: Terminal,
        result: Value,
        offered_inline: impl FnOnce(),
    ) -> Terminal {
        let Self {
            operation,
            reply,
            reminders,
            parent_start,
            caller,
            deadline,
            ..
        } = self;
        let Terminal::Notice {
            key,
            text,
            outcome,
            detail,
            batch_cmid,
            batch_members,
            startup_failure_seq,
        } = terminal
        else {
            return terminal;
        };
        if DeadlineClock::now() >= deadline
            || reply.is_closed()
            || caller.as_ref().is_some_and(|caller| caller.is_closed())
        {
            return Terminal::Notice {
                key,
                text,
                outcome,
                detail,
                batch_cmid,
                batch_members,
                startup_failure_seq,
            };
        }
        let record = &watch.record;
        let fallback = Terminal::Notice {
            key,
            outcome,
            detail,
            batch_cmid,
            batch_members,
            startup_failure_seq,
            text: format!(
                "{text}\nThis result may already have been returned inline to your call {operation}; ignore it if you saw it."
            ),
        };
        // Commit the fallback before allowing the caller to write and send its
        // receipt. A restart can then deliver the same completion by notice.
        if let Some(store) = delivery.store {
            let encoded = serde_json::to_string(&fallback).expect("terminal notice serializes");
            let saved = match store.watches_have_moved().await {
                // A start asks the target again how the turn ended.
                Ok(true) => in_ledger::offer(store, record).await,
                Ok(false) => store.save_peer_watch_terminal(record, &encoded).await,
                Err(error) => Err(error),
            };
            if saved.is_err() {
                return fallback;
            }
        }
        let key = (record.sender.clone(), operation);
        let (handoff, handed_off) = oneshot::channel();
        delivery
            .registry
            .inline_handoffs
            .lock()
            .insert(key.clone(), handoff);
        // Subscribe at offer time. A fast planner can act before the shim
        // reports its flush, so the handoff authorizes this earlier baseline.
        let events = delivery.hub.subscribe();
        let baseline = delivery.hub.next_event_seq(&record.sender);
        let offered = DeadlineClock::now() < deadline
            && caller.as_ref().is_none_or(|caller| !caller.is_closed())
            && baseline.is_some()
            && reply
                .send(Response {
                    result: Some(result),
                    reminders,
                })
                .is_ok();
        // The fallback was saved before offering the result. Only an
        // actual offer retires the open registration here; a closed/expired
        // window must stay in the asynchronous completion barrier.
        if offered {
            offered_inline();
        }
        let confirmed = offered
            && confirmed(
                delivery.hub,
                delivery.shutdown,
                &record.sender,
                handed_off,
                events,
                (parent_start, baseline.unwrap_or_default()),
            )
            .await;
        delivery.registry.inline_handoffs.lock().remove(&key);
        if confirmed {
            recovery::arm_startup_cleanup(delivery.hub, record, startup_failure_seq, None);
            Terminal::Discard
        } else {
            fallback
        }
    }
}

pub(super) async fn poll(deadline: DeadlineClock, window: &mut Option<Window>) -> bool {
    if let Some(active) = window {
        if std::mem::take(&mut active.first_poll) {
            return true;
        }
        let next = DeadlineClock::now() + Duration::from_millis(100);
        tokio::time::sleep_until(next.min(active.deadline).min(deadline)).await;
        if DeadlineClock::now() >= active.deadline
            && let Some(active) = window.take()
        {
            let _ = active.reply.send(Response {
                result: None,
                reminders: active.reminders,
            });
        }
        return DeadlineClock::now() < deadline;
    }
    poll_before(deadline).await
}

/// The calling MCP server flushed the reply to its output transport.
pub fn reply_handed_off(state: &AppState, sender: &str, operation: &str) {
    if let Some(handoff) = state
        .peer_watches
        .inline_handoffs
        .lock()
        .remove(&(sender.into(), operation.into()))
    {
        let _ = handoff.send(());
    }
}

async fn confirmed(
    hub: &Hub,
    shutdown: &tokio::sync::watch::Receiver<bool>,
    sender: &str,
    handed_off: oneshot::Receiver<()>,
    mut events: Events,
    (parent_start, baseline): (Option<u64>, u64),
) -> bool {
    let Ok(Ok(())) = tokio::time::timeout(Duration::from_secs(15), handed_off).await else {
        return false;
    };
    let mut next = parent_start.unwrap_or(baseline);
    if let Some(decision) = scan(hub, sender, baseline, &mut next) {
        return decision;
    }
    let deadline = DeadlineClock::now() + MAX_WATCH;
    while DeadlineClock::now() < deadline && !*shutdown.borrow() {
        match tokio::time::timeout(POLL, events.recv()).await {
            Ok(Ok(frame)) => {
                if let Outbound::Event { envelope } = frame.outbound()
                    && envelope.session_id == sender
                    && envelope.seq >= next
                {
                    next = envelope.seq.saturating_add(1);
                    if let Some(decision) = consumption(&envelope.event, envelope.seq >= baseline) {
                        return decision;
                    }
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => {
                if let Some(decision) = scan(hub, sender, baseline, &mut next) {
                    return decision;
                }
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => return false,
            Err(_) if hub.status(sender) != Some(Status::Busy) => return false,
            Err(_) => {}
        }
    }
    false
}

fn scan(hub: &Hub, sender: &str, baseline: u64, next: &mut u64) -> Option<bool> {
    let (rows, _) = hub.snapshot(sender)?;
    for envelope in rows {
        if envelope.seq < *next {
            continue;
        }
        *next = envelope.seq.saturating_add(1);
        if let Some(decision) = consumption(&envelope.event, envelope.seq >= baseline) {
            return Some(decision);
        }
    }
    None
}

fn consumption(event: &Event, after: bool) -> Option<bool> {
    match event {
        Event::TurnEnd { stop_reason, .. } => {
            Some(after && matches!(stop_reason.as_str(), "end_turn" | "EndTurn"))
        }
        Event::Update { update } => match update["sessionUpdate"].as_str() {
            Some("user_message_chunk")
                if update
                    .pointer("/_meta/cowboyDelivery")
                    .and_then(Value::as_str)
                    != Some("current_turn") =>
            {
                Some(false)
            }
            Some("agent_message_chunk" | "agent_thought_chunk" | "tool_call") if after => {
                Some(true)
            }
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(milliseconds: u64, limit: u64) -> Wait {
        let mut wait = Wait::new(
            "queue.submit",
            &json!({"notify":true,"wait_ms_before_async":milliseconds}),
            (milliseconds.min(limit), limit),
            "planner-operation",
        );
        let now = DeadlineClock::now();
        wait.anchor(now, now + Duration::from_millis(milliseconds + 5000));
        wait
    }

    #[tokio::test(start_paused = true)]
    async fn peer_watch_dispatch_uses_up_the_anchored_wait_window() {
        let mut wait = wait(5_000, 60_000);
        let mut receipt = json!({"notify":true});
        tokio::time::advance(Duration::from_secs(3)).await;
        let window = wait.start(&mut receipt).unwrap();
        assert_eq!(receipt["waited_ms"], 2000);
        tokio::time::advance(Duration::from_secs(2)).await;
        assert!(wait.start(&mut receipt).is_none());
        assert_eq!(receipt["waited_ms"], 0);
        drop(window);
    }

    #[test]
    fn peer_watch_zero_request_retains_the_negotiated_limit() {
        let mut wait = wait(0, 60_000);
        let mut receipt = json!({"notify":true});
        assert!(wait.start(&mut receipt).is_none());
        assert_eq!(receipt["waited_ms"], 0);
        assert_eq!(receipt["wait_limit_ms"], 60_000);
    }

    #[tokio::test(start_paused = true)]
    async fn peer_watch_recovers_fast_turn_end_after_global_fanout_lag() {
        let hub = super::super::tests::hub();
        let (_running, shutdown) = tokio::sync::watch::channel(false);
        let events = hub.subscribe();
        let baseline = hub.next_event_seq("me").unwrap();
        let (handoff, handed_off) = oneshot::channel();
        hub.push(
            "me",
            Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None,
            },
        );
        for _ in 0..2048 {
            hub.broadcast_peer_watches_updated("other-session");
        }
        handoff.send(()).unwrap();
        assert!(
            confirmed(
                &hub,
                &shutdown,
                "me",
                handed_off,
                events,
                (Some(baseline), baseline)
            )
            .await
        );
    }

    #[tokio::test(start_paused = true)]
    async fn peer_watch_inline_window_expires_and_leaves_the_watch_running() {
        let mut wait = wait(100, 60_000);
        let mut receipt = json!({"notify":true,"status":"accepted"});
        let mut window = wait.start(&mut receipt);
        let deadline = DeadlineClock::now() + MAX_WATCH;
        assert!(poll(deadline, &mut window).await);
        window
            .as_mut()
            .unwrap()
            .remind("waiting on approval".into());
        assert!(poll(deadline, &mut window).await);
        assert!(window.is_none());
        wait.finish(&mut receipt).await;
        assert_eq!(receipt["notify"], true);
        assert_eq!(receipt["waited_ms"], 100);
        assert_eq!(receipt["wait_limit_ms"], 60_000);
        assert_eq!(receipt["reminders"], json!(["waiting on approval"]));
        assert!(
            settle(
                PromptProgress::Finished {
                    stop_reason: "end_turn".into(),
                    echo_seq: 1,
                },
                true,
                Some(Status::Running)
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn peer_watch_inline_receipt_holds_the_result_on_replay() {
        let mut receipt =
            json!({"status":"accepted","notify":true,"watch":"old","result":{"session_id":"peer"}});
        Response {
            result: Some(json!({"outcome":"finished","stop_reason":"end_turn","reply_tail":"done","read":read_hint("peer")})),
            reminders: vec![],
        }.apply(&mut receipt);
        assert_eq!(receipt["notify"], "delivered_inline");
        assert_eq!(receipt["created"]["session_id"], "peer");
        assert_eq!(receipt["result"]["reply_tail"], "done");
        assert_eq!(
            replayed(None, "me", Some(receipt.clone()), "operation")
                .await
                .unwrap(),
            receipt
        );
    }

    #[tokio::test(start_paused = true)]
    async fn peer_watch_confirms_only_activity_after_handoff_in_the_same_turn() {
        let hub = super::super::tests::hub();
        let (_keep_running, shutdown) = tokio::sync::watch::channel(false);
        for (stop_reason, handed_off, expected) in [
            ("end_turn", true, true),
            ("cancelled", true, false),
            ("end_turn", false, false),
        ] {
            let events = hub.subscribe();
            let (send, receive) = oneshot::channel();
            let after = hub.next_event_seq("me").unwrap_or_default();
            if handed_off {
                send.send(()).unwrap();
            } else {
                drop(send);
            }
            hub.push(
                "me",
                Event::TurnEnd {
                    stop_reason: stop_reason.into(),
                    usage: None,
                },
            );
            assert_eq!(
                confirmed(&hub, &shutdown, "me", receive, events, (None, after)).await,
                expected
            );
        }
    }

    #[tokio::test]
    async fn peer_watch_inline_settlement_preserves_fallback_until_consumed() {
        let hub = super::super::tests::hub();
        let registry = Registry::default();
        let (_running, shutdown) = tokio::sync::watch::channel(false);
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        for id in ["me", "peer"] {
            store
                .insert_session(&crate::store::fixtures::session(id))
                .await
                .unwrap();
        }
        for (prompt, acknowledge) in [("confirmed", true), ("cancelled", false)] {
            let watch = Watch::new("me".into(), None, "peer".into(), prompt.into(), false);
            store.insert_peer_watch(&watch.record).await.unwrap();
            let mut wait = wait(5_000, 60_000);
            let mut receipt = json!({"notify":true,"status":"accepted"});
            let window = wait.start(&mut receipt).unwrap();
            let caller = async {
                wait.finish(&mut receipt).await;
                assert_eq!(receipt["notify"], "delivered_inline");
                assert_eq!(receipt["result"]["outcome"], "finished");
                let rows = store
                    .peer_watches_before_generation("other-generation")
                    .await
                    .unwrap();
                assert!(rows.iter().any(|row| row.prompt == prompt &&
                    row.terminal.as_deref().is_some_and(|value| value.contains(
                        "This result may already have been returned inline to your call planner-operation"
                    ))));
                let handoff = registry
                    .inline_handoffs
                    .lock()
                    .remove(&("me".into(), "planner-operation".into()))
                    .unwrap();
                if acknowledge {
                    hub.push(
                        "me",
                        Event::TurnEnd {
                            stop_reason: "end_turn".into(),
                            usage: None,
                        },
                    );
                    handoff.send(()).unwrap();
                }
            };
            let settlement = window.finish(
                Delivery {
                    hub: &hub,
                    store: Some(&store),
                    registry: &registry,
                    shutdown: &shutdown,
                },
                &watch,
                Terminal::notice(format!("peer:{prompt}"), "done".into()),
                json!({"outcome":"finished"}),
                || {},
            );
            let (_, terminal) = tokio::join!(caller, settlement);
            match terminal {
                Terminal::Discard => assert!(acknowledge),
                Terminal::Notice { key, text, .. } => {
                    assert!(!acknowledge);
                    assert_eq!(key, "peer:cancelled");
                    assert!(text.contains("ignore it if you saw it."));
                }
            }
        }
    }

    #[tokio::test]
    async fn delegation_refusal_inline_and_fallback_classify_without_legacy_pause_state() {
        use crate::server::capability_exposure::test_support::OWNER_ID;
        let fixture = super::super::tests::fixture().await;
        let state = &fixture.state;
        fixture.add("planner", "claude-code", false).await;
        fixture.add("executor", "codex", false).await;
        state.hub.set_setting(
            format!(
                "{}executor",
                crate::core::settings_keys::DELEGATION_TASK_PREFIX
            ),
            json!({"planner":"planner","task_id":"task"}),
        );
        let watch = Watch::new(
            "planner".into(),
            Some(OWNER_ID.into()),
            "executor".into(),
            "brief".into(),
            true,
        );
        let store = state.store.as_ref().unwrap();
        store.insert_peer_watch(&watch.record).await.unwrap();
        state.hub.set_status("executor", Status::Busy, None);
        state.hub.push_tagged(
            "executor",
            Event::Update {
                update: json!({
                    "sessionUpdate":"user_message_chunk","content":{"text":"brief"}
                }),
            },
            Some("brief".into()),
        );
        state.hub.push("executor", Event::Update { update: json!({
            "sessionUpdate":"agent_message_chunk","content":{"text":format!(
                "This content was flagged for possible cybersecurity risk.{}", "x".repeat(1500)
            )}
        })});
        state.hub.push(
            "executor",
            Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None,
            },
        );
        let resolved = resolve_prompt_progress(state, "executor", "brief")
            .await
            .unwrap();
        let outcome = settle(resolved.progress, true, Some(Status::Running)).unwrap();
        let (terminal, result) = completion(state, &watch, &outcome, resolved.summary.as_ref())
            .await
            .unwrap();
        let result = result.unwrap();
        assert_eq!(result["outcome"], "refused");
        assert_eq!(result["detail"], "cyber_flag");
        assert!(!result["reply_tail"].as_str().unwrap().contains("flagged"));
        assert!(result.get("paused_until_ms").is_none());
        let mut receipt =
            json!({"status":"accepted","notify":true,"result":{"session_id":"executor"}});
        let mut wait = wait(5_000, 60_000);
        let window = wait.start(&mut receipt).unwrap();
        let caller = async {
            wait.finish(&mut receipt).await;
            assert_eq!(receipt["notify"], "delivered_inline");
            assert_eq!(receipt["result"]["outcome"], "refused");
            assert_eq!(receipt["result"]["detail"], "cyber_flag");
            assert!(receipt["next"].as_str().unwrap().contains("do not resend"));
            let rows = store
                .peer_watches_before_generation("previous")
                .await
                .unwrap();
            let fallback: Value =
                serde_json::from_str(rows[0].terminal.as_deref().unwrap()).unwrap();
            assert_eq!(fallback["outcome"], "refused");
            assert_eq!(fallback["detail"], "cyber_flag");
            assert!(fallback["text"].as_str().unwrap().contains("do not resend"));
            drop(
                state
                    .peer_watches
                    .inline_handoffs
                    .lock()
                    .remove(&("planner".into(), "planner-operation".into()))
                    .unwrap(),
            );
        };
        let (_running, shutdown) = tokio::sync::watch::channel(false);
        let settlement = window.finish(
            Delivery {
                hub: &state.hub,
                store: Some(store),
                registry: &state.peer_watches,
                shutdown: &shutdown,
            },
            &watch,
            terminal,
            result,
            || {},
        );
        let (_, terminal) = tokio::join!(caller, settlement);
        assert_eq!(json!(terminal)["outcome"], "refused");
        let key = format!(
            "{}planner",
            crate::core::settings_keys::SESSION_SOL_DELEGATION_REFUSALS_PREFIX
        );
        assert!(store.get_setting(&key).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn peer_watch_dropped_waiter_leaves_the_normal_notice() {
        let hub = super::super::tests::hub();
        let registry = Registry::default();
        let (_running, shutdown) = tokio::sync::watch::channel(false);
        let mut wait = wait(100, 60_000);
        let window = wait.start(&mut json!({})).unwrap();
        drop(wait);
        let watch = Watch::new("me".into(), None, "peer".into(), "prompt".into(), false);
        let terminal = window
            .finish(
                Delivery {
                    hub: &hub,
                    store: None,
                    registry: &registry,
                    shutdown: &shutdown,
                },
                &watch,
                Terminal::notice("peer:prompt".into(), "done".into()),
                json!({"outcome":"finished"}),
                || panic!("closed window must not offer a result"),
            )
            .await;
        assert!(
            matches!(terminal, Terminal::Notice { key, text, .. } if key == "peer:prompt" && text == "done")
        );
    }

    #[tokio::test]
    async fn peer_watch_detached_writer_keeps_its_receipt_asynchronous() {
        let hub = super::super::tests::hub();
        let registry = Registry::default();
        let (_running, shutdown) = tokio::sync::watch::channel(false);
        let mut wait = wait(100, 60_000);
        let caller = wait.observe_caller();
        let mut receipt = json!({"notify":true});
        let window = wait.start(&mut receipt).unwrap();
        drop(caller);
        let watch = Watch::new("me".into(), None, "peer".into(), "prompt".into(), false);
        let terminal = window
            .finish(
                Delivery {
                    hub: &hub,
                    store: None,
                    registry: &registry,
                    shutdown: &shutdown,
                },
                &watch,
                Terminal::notice("peer:prompt".into(), "done".into()),
                json!({"outcome":"finished"}),
                || panic!("detached caller must not be offered a result"),
            )
            .await;
        wait.finish(&mut receipt).await;
        assert_eq!(receipt["notify"], true);
        assert!(receipt.get("result").is_none());
        assert!(registry.inline_handoffs.lock().is_empty());
        assert!(matches!(terminal, Terminal::Notice { text, .. } if text == "done"));
    }

    #[test]
    fn peer_watch_zero_path_limit_is_an_ordinary_watch() {
        let mut receipt = json!({"notify":true});
        assert!(wait(60_000, 0).start(&mut receipt).is_none());
        assert_eq!(receipt["waited_ms"], 0);
        assert_eq!(receipt["wait_limit_ms"], 0);
    }
}
