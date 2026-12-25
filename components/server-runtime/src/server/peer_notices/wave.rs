//! Coalesce the asynchronous completions of a parent's parallel watches.
//! Open registrations and settled notices move across the barrier together;
//! the sender's sole driver owns delivery, not the order in which children
//! happen to complete their Store writes.
use super::*;
use crate::core::Outbound;
use crate::server::notice_actor::wave as rules;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Weak;
use tokio::sync::{Notify, broadcast};

const MAX_WAVE_HOLD: Duration = rules::HOLD;

pub(super) fn is_wave_deferrable(
    outcome: &Outcome,
    terminal: &Terminal,
    summary: Option<&TurnSummary>,
) -> bool {
    let Terminal::Notice {
        text,
        outcome: None,
        ..
    } = terminal
    else {
        return false;
    };
    matches!(
        outcome,
        Outcome::Finished { stop_reason, .. }
            if matches!(stop_reason.as_str(), "EndTurn" | "end_turn")
    ) && !summary
        .map_or(text.as_str(), |turn| &turn.final_text)
        .lines()
        .any(|line| {
            let line = line.trim().to_ascii_lowercase();
            line.starts_with("status: needs_context") || line.starts_with("status: blocked")
        })
}

/// The generation is part of a restart record's identity, even though the
/// notice cmid (like an individual notice's) is tied to the logical prompt.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub(super) struct Member {
    target: String,
    prompt: String,
    generation: String,
}

impl From<&PeerWatch> for Member {
    fn from(record: &PeerWatch) -> Self {
        Self {
            target: record.target.clone(),
            prompt: record.prompt.clone(),
            generation: record.generation.clone(),
        }
    }
}

pub(super) struct Notice {
    pub(super) record: PeerWatch,
    pub(super) terminal: Terminal,
}

impl Notice {
    pub(super) fn key_text(&self) -> (&str, &str) {
        let Terminal::Notice { key, text, .. } = &self.terminal else {
            unreachable!("discarded watches never enter a wave");
        };
        (key, text)
    }
}

/// Weak entries keep the map bounded by unsettled delivery tasks. A wave
/// with held notices always has at least one such task (and watch slot).
#[derive(Default)]
pub(super) struct Waves(parking_lot::Mutex<HashMap<String, Weak<Wave>>>);

#[derive(Default)]
struct Wave {
    pending: parking_lot::Mutex<Pending>,
    changed: Notify,
    /// Held through the durable queue acknowledgement and row retirement.
    driver: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Pending {
    sequence: u64,
    held: Option<Held>,
}

struct Held {
    id: u64,
    first: DeadlineClock,
    force: bool,
    notices: Vec<Notice>,
    owner: Option<OwnerActivity>,
}

type Events = broadcast::Receiver<Arc<crate::core::FanoutFrame>>;

struct OwnerActivity {
    events: Events,
    floor: u64,
    queued_at_start: HashSet<String>,
}

impl OwnerActivity {
    fn new(hub: &Hub, sender: &str) -> Self {
        Self {
            events: hub.subscribe(),
            floor: hub.next_event_seq(sender).unwrap_or_default(),
            queued_at_start: owner_queue_ids(hub, sender),
        }
    }

    fn observed(&self, hub: &Hub, sender: &str) -> bool {
        hub.newest_owner_turn_in_retained_log(sender)
            .and_then(|scan| scan.newest_match)
            .is_some_and(|seq| seq >= self.floor)
            || owner_queue_ids(hub, sender)
                .iter()
                .any(|id| !self.queued_at_start.contains(id))
    }

    async fn next(&mut self, hub: &Hub, sender: &str) -> bool {
        match self.events.recv().await {
            Ok(frame) => match frame.outbound() {
                Outbound::Event { envelope } => {
                    envelope.session_id == sender
                        && envelope.seq >= self.floor
                        && crate::prompt_origin::is_owner_chunk(envelope)
                }
                Outbound::SyncPatch { state, value, .. }
                    if state.strip_prefix("queue:") == Some(sender) =>
                {
                    // Observe the submitted row even if it already drained
                    // by the time this subscriber sees the Hub's snapshot.
                    value["queue"].as_array().is_some_and(|rows| {
                        rows.iter().any(|row| {
                            row["origin"]["kind"] == "owner"
                                && row["initiator"]["kind"] == "owner"
                                && row["id"]
                                    .as_str()
                                    .is_some_and(|id| !self.queued_at_start.contains(id))
                        })
                    })
                }
                _ => false,
            },
            Err(broadcast::error::RecvError::Lagged(_)) => self.observed(hub, sender),
            // It is no longer safe to wait on owner activity.
            Err(broadcast::error::RecvError::Closed) => true,
        }
    }
}

fn owner_queue_ids(hub: &Hub, sender: &str) -> HashSet<String> {
    hub.queue_and_drafts(sender, |_| true)
        .map(|(queue, _)| {
            queue
                .into_iter()
                .filter(|row| {
                    crate::prompt_origin::compute_dispatch_origin(
                        row.origin.as_ref(),
                        row.initiator.as_ref(),
                    )
                    .is_owner()
                })
                .map(|row| row.id)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) struct Ticket {
    wave: Arc<Wave>,
    id: u64,
    sender: String,
}

impl Waves {
    /// Called under the open-registration fence, so a last/urgent completion
    /// cannot flush before another settling watch has joined the buffer.
    pub(super) fn push(&self, hub: &Hub, notice: Notice, deferrable: bool, open: usize) -> Ticket {
        let sender = notice.record.sender.clone();
        let wave = {
            let mut waves = self.0.lock();
            waves.retain(|_, wave| wave.strong_count() != 0);
            if let Some(wave) = waves.get(&sender).and_then(Weak::upgrade) {
                wave
            } else {
                let wave = Arc::new(Wave::default());
                waves.insert(sender.clone(), Arc::downgrade(&wave));
                wave
            }
        };
        let id = {
            let mut pending = wave.pending.lock();
            if pending.held.is_none() {
                pending.sequence += 1;
                pending.held = Some(Held {
                    id: pending.sequence,
                    first: DeadlineClock::now(),
                    force: false,
                    notices: Vec::new(),
                    owner: Some(OwnerActivity::new(hub, &sender)),
                });
            }
            let held = pending.held.as_mut().unwrap();
            held.force |= rules::leaves_now(deferrable, open);
            held.notices.push(notice);
            held.id
        };
        wave.changed.notify_one();
        Ticket { wave, id, sender }
    }

    pub(super) fn flush(&self, sender: &str) {
        if let Some(wave) = self.0.lock().get(sender).and_then(Weak::upgrade) {
            wave.request_flush();
        }
    }
}

impl Wave {
    fn request_flush(&self) {
        if let Some(held) = self.pending.lock().held.as_mut() {
            held.force = true;
            self.changed.notify_one();
        }
    }
}

impl Ticket {
    pub(super) async fn deliver(self, state: &AppState) {
        self.deliver_with_hold(state, MAX_WAVE_HOLD).await;
    }

    async fn deliver_with_hold(self, state: &AppState, hold: Duration) {
        let _driver = self.wave.driver.lock().await;
        let Some(notices) = self.wait_for_batch(state, hold).await else {
            return;
        };
        let mut batch = Batch::new(notices);
        let mut delay = POLL;
        while !*state.shutdown.borrow() {
            match batch.settle(state).await {
                Ok(()) => return,
                Err(error) => {
                    tracing::warn!(sender = %self.sender, %error, "peer wave settlement will retry");
                }
            }
            if !recovery::backoff(&state.shutdown, &mut delay).await {
                return;
            }
        }
    }

    async fn wait_for_batch(&self, state: &AppState, hold: Duration) -> Option<Vec<Notice>> {
        if *state.shutdown.borrow() {
            return None;
        }
        let (mut owner, deadline) = {
            let mut pending = self.wave.pending.lock();
            let held = pending.held.as_mut().filter(|held| held.id == self.id)?;
            (
                held.owner
                    .take()
                    .unwrap_or_else(|| OwnerActivity::new(&state.hub, &self.sender)),
                held.first + hold,
            )
        };
        let mut shutdown = state.shutdown.clone();
        if owner.observed(&state.hub, &self.sender) {
            self.wave.request_flush();
        }
        loop {
            if *shutdown.borrow() {
                return None; // individual terminal outcomes are already durable
            }
            {
                let mut pending = self.wave.pending.lock();
                let held = pending.held.as_ref()?;
                if held.force || DeadlineClock::now() >= deadline {
                    return pending.held.take().map(|held| held.notices);
                }
            }
            tokio::select! {
                () = self.wave.changed.notified() => {}
                () = tokio::time::sleep_until(deadline) => {}
                _ = shutdown.wait_for(|stopping| *stopping) => return None,
                owner_prompt = owner.next(&state.hub, &self.sender) => {
                    if owner_prompt {
                        self.wave.request_flush();
                    }
                }
            }
        }
    }
}

fn batch_cmid(notices: &[Notice]) -> String {
    let members: Vec<_> = notices
        .iter()
        .map(|notice| {
            let record = &notice.record;
            (&*record.sender, &*record.target, &*record.prompt)
        })
        .collect();
    rules::notice_id(&members)
}

pub(super) fn combined_text(notices: &[&Notice]) -> String {
    let texts: Vec<_> = notices.iter().map(|notice| notice.key_text().1).collect();
    rules::combined(&texts)
}

/// A durable delivery job. A batch rebuilt from S1-tagged `peer_watches`
/// rows keeps its recorded cmid and manifest.
pub(super) struct Batch {
    notices: Vec<Notice>,
    cmid: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    members: Vec<Member>,
    confirmed: bool,
}

impl Batch {
    fn new(mut notices: Vec<Notice>) -> Self {
        notices.sort_by(|a, b| {
            (&a.record.target, &a.record.prompt).cmp(&(&b.record.target, &b.record.prompt))
        });
        let cmid = (notices.len() > 1).then(|| batch_cmid(&notices));
        let members = notices
            .iter()
            .map(|notice| Member::from(&notice.record))
            .collect();
        Self {
            notices,
            cmid,
            members,
            confirmed: false,
        }
    }

    fn sender(&self) -> &str {
        &self.notices[0].record.sender
    }

    /// Commit the whole batch as one atomic wave (or single) notice: the
    /// ledger row, the recipient's queue copy and every member watch's
    /// retirement land in one transaction, so a crash can neither split the
    /// wave nor deliver it twice.
    pub(super) async fn settle(&mut self, state: &AppState) -> anyhow::Result<()> {
        let Some(store) = &state.store else {
            self.submit_without_store(state);
            return Ok(());
        };
        if self.confirmed {
            return Ok(());
        }
        if let Some(cmid) = &self.cmid {
            recovery::enqueue_confirmed_batch(state, store, &self.notices, cmid).await?;
        } else {
            let notice = &self.notices[0];
            let (key, text) = notice.key_text();
            recovery::enqueue_confirmed(
                state,
                store,
                &notice.record,
                key,
                text,
                notice.terminal.startup_failure_seq(),
            )
            .await?;
        }
        self.confirmed = true;
        Ok(())
    }

    fn submit_without_store(&self, state: &AppState) {
        let notices: Vec<_> = self
            .notices
            .iter()
            .filter(|notice| deliverable_title(&state.hub, &notice.record).is_some())
            .collect();
        if notices.is_empty() {
            return;
        }
        if let Some(cmid) = &self.cmid {
            for notice in &notices {
                recovery::arm_startup_cleanup(
                    &state.hub,
                    &notice.record,
                    notice.terminal.startup_failure_seq(),
                    Some(cmid),
                );
            }
            let key = cmid
                .strip_prefix(crate::agent_model::PEER_NOTICE_PREFIX)
                .expect("wave cmid");
            state
                .hub
                .submit_peer_notice(self.sender(), key, combined_text(&notices));
        } else {
            let (key, text) = notices[0].key_text();
            let cmid = format!("{}{key}", crate::agent_model::PEER_NOTICE_PREFIX);
            recovery::arm_startup_cleanup(
                &state.hub,
                &notices[0].record,
                notices[0].terminal.startup_failure_seq(),
                Some(&cmid),
            );
            state
                .hub
                .submit_peer_notice(self.sender(), key, text.to_owned());
        }
    }
}

/// Group already-tagged batches before recovering any individual row. In
/// particular, do not deliver an untagged sibling from a partially written
/// manifest under its old individual cmid.
pub(super) fn recover_batches(rows: Vec<PeerWatch>) -> (Vec<Batch>, Vec<PeerWatch>) {
    let mut membership = HashMap::new();
    let mut manifests = BTreeMap::new();
    for record in &rows {
        let Some(encoded) = &record.terminal else {
            continue;
        };
        if let Ok(Terminal::Notice {
            batch_cmid: Some(cmid),
            batch_members,
            ..
        }) = serde_json::from_str::<Terminal>(encoded)
        {
            let key = (record.sender.clone(), cmid);
            membership.insert((record.sender.clone(), Member::from(record)), key.clone());
            for member in &batch_members {
                membership.insert((record.sender.clone(), member.clone()), key.clone());
            }
            manifests.entry(key).or_insert(batch_members);
        }
    }
    let mut grouped: BTreeMap<_, Vec<Notice>> = BTreeMap::new();
    let mut singles = Vec::new();
    for record in rows {
        let key = (record.sender.clone(), Member::from(&record));
        let terminal = record
            .terminal
            .as_ref()
            .and_then(|text| serde_json::from_str(text).ok());
        if let Some(batch) = membership.get(&key)
            && let Some(terminal @ Terminal::Notice { .. }) = terminal
        {
            grouped
                .entry(batch.clone())
                .or_default()
                .push(Notice { record, terminal });
        } else {
            singles.push(record);
        }
    }
    let batches = grouped
        .into_iter()
        .map(|(key, notices)| {
            let mut batch = Batch::new(notices);
            let members = manifests.remove(&key).unwrap_or_default();
            if !members.is_empty() {
                batch.members = members;
            }
            batch.cmid = Some(key.1);
            batch
        })
        .collect();
    (batches, singles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{DispatchReq, Envelope, Event, PersistenceHealth, StoreSink};
    use crate::prompt_origin::{DeliveryOrigin, RequestCaller};
    use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};

    struct Scenario {
        fixture: Fixture,
        stop: tokio::sync::watch::Sender<bool>,
        writer: tokio::task::JoinHandle<()>,
    }

    impl Scenario {
        async fn new(targets: &[&str]) -> Self {
            let mut fixture = super::super::tests::fixture().await;
            fixture.add("planner", "claude-code", false).await;
            for target in targets {
                fixture.add(target, "codex", false).await;
            }
            // This fixture uses the actual pending queue and Store ACK path.
            // Other AppState services are not involved in peer notice delivery.
            let state = Arc::get_mut(&mut fixture.state).unwrap();
            let health = Arc::new(PersistenceHealth::default());
            let (sink, writes) = StoreSink::channel(1024, health.clone());
            let hub = Hub::with_store(Some(sink));
            for meta in state.hub.session_list() {
                assert!(hub.project_persisted_session(meta));
            }
            let (stop, shutdown) = tokio::sync::watch::channel(false);
            state.hub = hub.clone();
            state.shutdown = shutdown.clone();
            hub.set_status("planner", Status::Exited, None);
            let writer = tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
                state.store.as_ref().unwrap().clone(),
                writes,
                health,
                shutdown,
                Some(hub.store_ack_sink()),
            ));
            Self {
                fixture,
                stop,
                writer,
            }
        }

        fn state(&self) -> &Arc<AppState> {
            &self.fixture.state
        }

        fn store(&self) -> &Store {
            self.state().store.as_ref().unwrap()
        }

        async fn register(&self, target: &str) -> (Watch, registry::Registration) {
            let watch = watch(target);
            self.store().insert_peer_watch(&watch.record).await.unwrap();
            let registration = registry::Registration::new(
                self.state().clone(),
                reserve().unwrap().unwrap(),
                &watch,
            );
            (watch, registration)
        }

        fn settle(
            &self,
            (watch, registration): (Watch, registry::Registration),
            outcome: Outcome,
            reply: &str,
        ) -> tokio::task::JoinHandle<()> {
            let state = self.state().clone();
            let summary = TurnSummary {
                final_text: reply.to_owned(),
                tool_calls: 0,
                usage: None,
            };
            tokio::spawn(async move {
                let settled = finish_watch(
                    &state,
                    &registration,
                    &watch,
                    &outcome,
                    Some(&summary),
                    &mut None,
                )
                .await;
                recovery::finish_live(&state, &registration, &watch.record, settled).await;
            })
        }

        fn queue(&self) -> Vec<crate::core::QueuedMessage> {
            self.state()
                .hub
                .queue_and_drafts("planner", |_| true)
                .unwrap()
                .0
        }

        fn dispatches(&self) -> tokio::sync::mpsc::Receiver<DispatchReq> {
            let (tx, rx) = tokio::sync::mpsc::channel(8);
            self.state().hub.set_dispatch_tx(tx);
            rx
        }

        async fn retired(&self, target: &str) {
            tokio::time::timeout(Duration::from_secs(5), async {
                while self.state().peer_watches.has_open_watch_for_target(target) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
        }

        async fn rows(&self) -> Vec<PeerWatch> {
            self.store()
                .peer_watches_before_generation("unrelated-generation")
                .await
                .unwrap()
        }

        async fn finish(self) {
            self.stop.send(true).unwrap();
            self.writer.await.unwrap();
        }
    }

    fn watch(target: &str) -> Watch {
        Watch::new(
            "planner".into(),
            Some(OWNER_ID.into()),
            target.into(),
            "brief".into(),
            false,
        )
    }

    fn completed() -> Outcome {
        Outcome::Finished {
            stop_reason: "EndTurn".into(),
            echo_seq: 1,
        }
    }

    fn notice(record: PeerWatch) -> Notice {
        let key = format!("{}:{}", record.target, record.prompt);
        let text = format!(
            "[Matrix] Session {} finished: EndTurn. STATUS: done",
            record.target
        );
        Notice {
            record,
            terminal: Terminal::notice(key, text),
        }
    }

    async fn join(task: tokio::task::JoinHandle<()>) {
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("wave must settle")
            .unwrap();
    }

    async fn dispatch(rx: &mut tokio::sync::mpsc::Receiver<DispatchReq>) -> DispatchReq {
        let req = tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(rx.try_recv().is_err(), "only one dispatch");
        req
    }

    #[test]
    fn peer_wave_defers_only_clean_end_turns_using_the_full_reply() {
        let no_summary = Terminal::notice(
            "key".into(),
            "  STATUS: BLOCKED: awaiting a decision  ".into(),
        );
        assert!(!is_wave_deferrable(&completed(), &no_summary, None));
        let clean = Terminal::notice("key".into(), "done".into());
        assert!(is_wave_deferrable(&completed(), &clean, None));
        assert!(is_wave_deferrable(
            &Outcome::Finished {
                stop_reason: "end_turn".into(),
                echo_seq: 1,
            },
            &clean,
            None
        ));
        for final_text in [
            format!("  StAtUs: needs_context\n{}", "x".repeat(2_000)),
            "finished\n\tSTATUS: BLOCKED\nneed a decision".into(),
        ] {
            let summary = TurnSummary {
                final_text,
                tool_calls: 0,
                usage: None,
            };
            assert!(!is_wave_deferrable(&completed(), &clean, Some(&summary)));
        }
        for outcome in [
            Outcome::Finished {
                stop_reason: "MaxTokens".into(),
                echo_seq: 1,
            },
            Outcome::Finished {
                stop_reason: "cancelled".into(),
                echo_seq: 1,
            },
            Outcome::Stopped(Status::Crashed),
            Outcome::Ended,
            Outcome::Withdrawn,
            Outcome::Drafted,
            Outcome::Gone,
        ] {
            assert!(!is_wave_deferrable(&outcome, &clean, None));
        }
        assert!(!is_wave_deferrable(&completed(), &Terminal::Discard, None));
        assert!(!is_wave_deferrable(
            &completed(),
            &Terminal::refused("key".into(), "refusal".into(), "detail"),
            None
        ));
    }

    #[tokio::test]
    async fn peer_wave_one_watch_dispatches_immediately_with_its_original_id() {
        let scenario = Scenario::new(&["first"]).await;
        let mut rx = scenario.dispatches();
        let watch = scenario.register("first").await;
        join(scenario.settle(watch, completed(), "STATUS: done")).await;
        let req = dispatch(&mut rx).await;
        assert_eq!(req.cmid.as_deref(), Some("session-notice:first:brief"));
        assert!(req.text.contains("Session first"));
        assert_eq!(
            req.dispatch_origin,
            DeliveryOrigin::cowboy("session_notice")
        );
        assert!(scenario.rows().await.is_empty());
        scenario.finish().await;
    }

    #[tokio::test]
    async fn peer_wave_three_parallel_clean_completions_hold_then_dispatch_one_sorted_batch() {
        let scenario = Scenario::new(&["a", "b", "c"]).await;
        let mut rx = scenario.dispatches();
        let first = scenario.register("b").await;
        let second = scenario.register("a").await;
        let third = scenario.register("c").await;
        let first = scenario.settle(first, completed(), "STATUS: done\nresult b");
        scenario.retired("b").await;
        assert!(rx.try_recv().is_err());
        let saved = scenario.rows().await;
        assert!(
            saved
                .iter()
                .find(|row| row.target == "b")
                .unwrap()
                .terminal
                .is_some()
        );
        assert_eq!(
            scenario
                .state()
                .hub
                .session_info("planner")
                .unwrap()
                .meta
                .awaiting
                .unwrap()
                .delegations,
            2
        );
        let second = scenario.settle(second, completed(), "STATUS: done\nresult a");
        scenario.retired("a").await;
        assert!(rx.try_recv().is_err());
        let third = scenario.settle(third, completed(), "STATUS: done\nresult c");
        tokio::join!(join(first), join(second), join(third));
        let req = dispatch(&mut rx).await;
        let expected = batch_cmid(&[
            notice(watch("a").record),
            notice(watch("b").record),
            notice(watch("c").record),
        ]);
        assert_eq!(req.cmid.as_deref(), Some(expected.as_str()));
        assert!(
            req.text
                .starts_with("[Matrix] 3 watched sessions finished:")
        );
        let order = ["1. Session a", "2. Session b", "3. Session c"]
            .map(|text| req.text.find(text).unwrap());
        assert!(order[0] < order[1] && order[1] < order[2]);
        assert!(scenario.rows().await.is_empty());
        assert!(scenario.queue().is_empty());
        scenario.finish().await;
    }

    #[tokio::test]
    async fn peer_wave_urgent_sibling_flushes_held_notices_even_with_an_open_watch() {
        for (outcome, reply) in [
            (completed(), "STATUS: needs_context"),
            (completed(), "STATUS: blocked"),
            (Outcome::Stopped(Status::Crashed), ""),
        ] {
            let scenario = Scenario::new(&["clean", "urgent", "slow"]).await;
            let first = scenario.register("clean").await;
            let urgent = scenario.register("urgent").await;
            let slow = scenario.register("slow").await;
            let first = scenario.settle(first, completed(), "STATUS: done");
            scenario.retired("clean").await;
            assert!(scenario.queue().is_empty());
            let urgent = scenario.settle(urgent, outcome, reply);
            tokio::join!(join(first), join(urgent));
            let queue = scenario.queue();
            assert_eq!(queue.len(), 1);
            assert!(
                queue[0]
                    .cmid
                    .as_deref()
                    .unwrap()
                    .starts_with("session-notice:wave:")
            );
            assert!(queue[0].text.contains("Session clean"));
            assert!(queue[0].text.contains("Session urgent"));
            assert!(
                scenario
                    .state()
                    .peer_watches
                    .has_open_watch_for_target("slow")
            );
            assert_eq!(scenario.rows().await.len(), 1);
            drop(slow);
            scenario.finish().await;
        }
    }

    #[tokio::test]
    async fn peer_wave_owner_submit_or_echo_flushes_held_completions() {
        for submit in [true, false] {
            let scenario = Scenario::new(&["clean", "slow"]).await;
            let first = scenario.register("clean").await;
            let slow = scenario.register("slow").await;
            let first = scenario.settle(first, completed(), "STATUS: done");
            scenario.retired("clean").await;
            let hub = &scenario.state().hub;
            // Neither a peer submit nor an unmatched worker echo may end the barrier.
            hub.submit(
                "planner",
                "peer".into(),
                vec![],
                Some("peer".into()),
                &RequestCaller::agent("slow"),
            );
            hub.push_tagged_from_worker("planner", Event::Update { update: json!({
                "sessionUpdate":"user_message_chunk","content":{"type":"text","text":"unmatched"}
            }) }, Some("not-owner".into()));
            tokio::task::yield_now().await;
            assert!(
                scenario
                    .queue()
                    .iter()
                    .all(|row| row.cmid.as_deref() != Some("session-notice:clean:brief"))
            );
            if submit {
                hub.submit(
                    "planner",
                    "owner".into(),
                    vec![],
                    Some("owner".into()),
                    &RequestCaller::Person,
                );
            } else {
                hub.record_prompt_dispatch(
                    "planner",
                    "owner".into(),
                    DeliveryOrigin::Owner,
                    DeliveryOrigin::Owner,
                    1,
                );
                hub.push_tagged_from_worker("planner", Event::Update { update: json!({
                    "sessionUpdate":"user_message_chunk","content":{"type":"text","text":"owner"}
                }) }, Some("owner".into()));
            }
            join(first).await;
            assert_eq!(
                scenario
                    .queue()
                    .iter()
                    .filter(|row| row.cmid.as_deref() == Some("session-notice:clean:brief"))
                    .count(),
                1
            );
            assert!(
                scenario
                    .state()
                    .peer_watches
                    .has_open_watch_for_target("slow")
            );
            drop(slow);
            scenario.finish().await;
        }
    }

    #[tokio::test]
    async fn peer_wave_preexisting_owner_queue_is_not_a_new_submit() {
        let hub = super::super::tests::hub();
        hub.set_status("me", Status::Busy, None);
        hub.submit(
            "me",
            "already queued".into(),
            vec![],
            Some("old".into()),
            &RequestCaller::Person,
        );
        let mut activity = OwnerActivity::new(&hub, "me");
        assert!(!activity.observed(&hub, "me"));
        hub.submit(
            "me",
            "new owner prompt".into(),
            vec![],
            Some("new".into()),
            &RequestCaller::Person,
        );
        assert!(activity.observed(&hub, "me"));
        tokio::time::timeout(Duration::from_secs(1), async {
            while !activity.next(&hub, "me").await {}
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn peer_wave_attention_flushes_a_held_completion_without_waiting_for_siblings() {
        let scenario = Scenario::new(&["clean", "slow"]).await;
        let clean = scenario.register("clean").await;
        let slow = scenario.register("slow").await;
        let first = scenario.settle(clean, completed(), "STATUS: done");
        scenario.retired("clean").await;
        scenario.state().peer_watches.flush_for_sender("planner");
        join(first).await;
        assert_eq!(scenario.queue().len(), 1);
        assert!(
            scenario
                .state()
                .peer_watches
                .has_open_watch_for_target("slow")
        );
        drop(slow);
        scenario.finish().await;
    }

    #[tokio::test]
    async fn peer_wave_first_held_deadline_flushes_even_with_a_slow_sibling() {
        let scenario = Scenario::new(&["clean", "slow"]).await;
        let (clean, registration) = scenario.register("clean").await;
        let slow = scenario.register("slow").await;
        let notice = notice(clean.record);
        assert_eq!(
            recovery::capture_live(scenario.state(), &notice.record, &notice.terminal).await,
            Some(true)
        );
        let ticket = registration.settle(notice, true);
        let hold = Duration::from_secs(10);
        tokio::time::pause();
        let mut delivery = Box::pin(ticket.deliver_with_hold(scenario.state(), hold));
        assert!(futures::poll!(&mut delivery).is_pending());
        assert!(scenario.queue().is_empty());
        tokio::time::advance(hold).await;
        tokio::time::resume();
        tokio::time::timeout(Duration::from_secs(5), delivery)
            .await
            .unwrap();
        assert_eq!(
            scenario.queue()[0].cmid.as_deref(),
            Some("session-notice:clean:brief")
        );
        assert!(
            scenario
                .state()
                .peer_watches
                .has_open_watch_for_target("slow")
        );
        drop(slow);
        drop(registration);
        scenario.finish().await;
    }

    async fn partially_tagged_batch(scenario: &Scenario) -> String {
        let mut notices = Vec::new();
        for target in ["a", "b", "c"] {
            let mut w = watch(target);
            w.record.generation = "old-controller".into();
            scenario.store().insert_peer_watch(&w.record).await.unwrap();
            let notice = notice(w.record);
            recovery::save_terminal(scenario.store(), &notice.record, &notice.terminal)
                .await
                .unwrap();
            notices.push(notice);
        }
        let mut batch = Batch::new(notices);
        let cmid = batch.cmid.take().unwrap();
        // A crash after only one member was assigned the combined id.
        let tagged = &mut batch.notices[1];
        tagged.terminal.set_batch(&cmid, &batch.members);
        recovery::save_terminal(scenario.store(), &tagged.record, &tagged.terminal)
            .await
            .unwrap();
        cmid
    }

    #[tokio::test]
    async fn peer_wave_restart_reconstructs_a_partially_persisted_batch_before_enqueueing() {
        let scenario = Scenario::new(&["a", "b", "c"]).await;
        let cmid = partially_tagged_batch(&scenario).await;
        let (mut batches, singles) = recover_batches(scenario.rows().await);
        assert!(singles.is_empty());
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].notices.len(), 3);
        batches[0].settle(scenario.state()).await.unwrap();
        let queue = scenario.queue();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].cmid.as_deref(), Some(cmid.as_str()));
        assert!(
            queue[0]
                .text
                .starts_with("[Matrix] 3 watched sessions finished:")
        );
        assert!(scenario.rows().await.is_empty());
        scenario.finish().await;
    }

    #[tokio::test]
    async fn peer_wave_commit_is_atomic_and_a_retried_settle_reuses_the_acknowledged_row() {
        let scenario = Scenario::new(&["a", "b", "c"]).await;
        let cmid = partially_tagged_batch(&scenario).await;
        let (mut batches, singles) = recover_batches(scenario.rows().await);
        assert!(singles.is_empty());
        let batch = &mut batches[0];
        recovery::enqueue_confirmed_batch(
            scenario.state(),
            scenario.store(),
            &batch.notices,
            &cmid,
        )
        .await
        .unwrap();
        // One transaction wrote the wave row, the queue copy and retired
        // every member watch: no partial retirement window remains.
        assert!(scenario.rows().await.is_empty());
        let original = scenario.queue().pop().unwrap();
        let ledger = scenario
            .store()
            .peer_notice("planner", &cmid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ledger.notice_kind, crate::store::PeerNoticeKind::Wave);
        assert_eq!(ledger.member_keys.len(), 3);
        // A retried settle (the caller never saw the acknowledgement) reuses
        // the acknowledged row and ledger entry.
        batch.settle(scenario.state()).await.unwrap();
        recovery::enqueue_confirmed_batch(
            scenario.state(),
            scenario.store(),
            &batch.notices,
            &cmid,
        )
        .await
        .unwrap();
        let queue = scenario.queue();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].id, original.id);
        assert_eq!(queue[0].cmid, original.cmid);
        assert_eq!(queue[0].text, original.text);
        scenario.finish().await;
    }

    #[tokio::test]
    async fn peer_wave_shutdown_leaves_held_outcomes_durable_for_recovery() {
        let scenario = Scenario::new(&["clean", "slow"]).await;
        // Simulate a watch whose initial best-effort record was not saved.
        // We must capture it before it can wait in the buffer.
        let clean = watch("clean");
        let registration = registry::Registration::new(
            scenario.state().clone(),
            reserve().unwrap().unwrap(),
            &clean,
        );
        let slow = scenario.register("slow").await;
        let first = scenario.settle((clean, registration), completed(), "STATUS: done");
        scenario.retired("clean").await;
        assert!(scenario.queue().is_empty());
        let rows = scenario.rows().await;
        let saved = rows.iter().find(|row| row.target == "clean").unwrap();
        assert!(saved.terminal.is_some());
        scenario.stop.send(true).unwrap();
        join(first).await;
        assert!(scenario.queue().is_empty());
        assert_eq!(scenario.rows().await, rows);
        drop(slow);
        scenario.finish().await;
    }

    #[tokio::test]
    async fn peer_wave_restart_retires_all_members_when_the_batch_already_echoed() {
        let scenario = Scenario::new(&["a", "b", "c"]).await;
        let cmid = partially_tagged_batch(&scenario).await;
        super::super::tests::trust_notice_dispatch(
            scenario.store(),
            "planner",
            &cmid,
            crate::prompt_origin::DeliveryOrigin::cowboy("session_notice"),
        )
        .await;
        scenario.store().upsert_event_batch(&[Envelope {
            session_id: "planner".into(),
            seq: 100,
            cmid: Some(cmid.clone()),
            event: Event::Update { update: json!({
                "sessionUpdate": "user_message_chunk", "content": {"type":"text","text":"batch"}
            }) },
        }], &[("planner".to_owned(), 101)].into()).await.unwrap();
        assert!(
            scenario
                .store()
                .has_peer_notice_echo("planner", &cmid)
                .await
                .unwrap()
        );
        let (mut batches, singles) = recover_batches(scenario.rows().await);
        assert!(singles.is_empty());
        assert_eq!(batches.len(), 1);
        batches[0].settle(scenario.state()).await.unwrap();
        assert!(scenario.rows().await.is_empty());
        assert!(scenario.queue().is_empty());
        scenario.finish().await;
    }

    #[test]
    fn peer_wave_strips_both_notice_envelopes() {
        let current = notice(watch("current").record);
        let mut legacy = notice(watch("legacy").record);
        legacy.terminal = Terminal::notice(
            "legacy:brief".into(),
            "[Cowboy] Session legacy finished: EndTurn. STATUS: done".into(),
        );
        let text = combined_text(&[&current, &legacy]);
        assert_eq!(
            text,
            "[Matrix] 2 watched sessions finished:\n\n1. Session current finished: EndTurn. STATUS: done\n\n2. Session legacy finished: EndTurn. STATUS: done"
        );
    }

    #[test]
    fn peer_wave_text_bound_keeps_all_members_and_unicode_boundaries() {
        let notices: Vec<_> = (0..MAX_WATCHES)
            .map(|index| {
                let mut n = notice(watch(&format!("member-{index}")).record);
                n.terminal = Terminal::notice(
                    format!("member-{index}:brief"),
                    format!("Session member-{index} {} EndTurn", "😃".repeat(2_000)),
                );
                n
            })
            .collect();
        let refs: Vec<_> = notices.iter().collect();
        let text = combined_text(&refs);
        assert!(text.chars().count() <= rules::MAX_CHARS);
        assert!(text.contains("256. Session member-255"));
    }

    /// The actor tells what the tasks tell, in the same order and with the same
    /// IDs and texts: random results, ends without one, and flushes.
    #[tokio::test]
    async fn the_actor_makes_the_same_waves() {
        use crate::actor_runtime::tests::notices::Planner;
        use crate::server::notice_actor::watches::Command;
        use rand::{Rng as _, SeedableRng as _, rngs::StdRng};

        let targets = ["one", "two", "three"];
        let scenario = Scenario::new(&targets).await;
        let registry = &scenario.state().peer_watches;
        let mut sizes = HashSet::new();
        for seed in 0..25 {
            let mut rng = StdRng::seed_from_u64(seed);
            let mut actor = Planner::new().await;
            let (mut open, mut tickets) = (Vec::new(), Vec::<Ticket>::new());
            for step in 0..40 {
                let picked = (!open.is_empty()).then(|| rng.gen_range(0..open.len()));
                let command = match (rng.gen_range(0..8), picked) {
                    (0..=2, _) | (_, None) => {
                        let mut watch = watch(targets[rng.gen_range(0..3)]);
                        watch.record.prompt = format!("{seed}-{step}");
                        let registration = registry::Registration::new(
                            scenario.state().clone(),
                            reserve().unwrap().unwrap(),
                            &watch,
                        );
                        let record = watch.record.clone();
                        open.push((watch, registration));
                        Command::Begin {
                            work: format!("{seed}-{step}"),
                            target: record.target,
                            prompt: record.prompt,
                            owner: record.owner,
                            kind: record.kind,
                            sender_born_ms: None,
                            target_born_ms: None,
                            clear_generation: 0,
                        }
                    }
                    (7, _) => {
                        registry.flush_for_sender("planner");
                        Command::Flush
                    }
                    (kind, Some(at)) => {
                        let (watch, registration) = open.remove(at);
                        let (target, prompt) =
                            (watch.record.target.clone(), watch.record.prompt.clone());
                        if kind == 6 {
                            registration.hide();
                            Command::Drop { target, prompt }
                        } else {
                            let may_wait = rng.gen_bool(0.7);
                            let notice = notice(watch.record);
                            let text = notice.key_text().1.to_owned();
                            tickets.push(registration.settle(notice, may_wait));
                            Command::Settle {
                                target,
                                prompt,
                                text,
                                may_wait,
                            }
                        }
                    }
                };
                // Take the batch as its driver would.
                let batch = tickets.last().and_then(|ticket| {
                    let mut pending = ticket.wave.pending.lock();
                    let forced = pending.held.as_ref().is_some_and(|held| held.force);
                    forced.then(|| pending.held.take().unwrap().notices)
                });
                let today: Vec<_> = batch
                    .map(Batch::new)
                    .map(|batch| {
                        sizes.insert(batch.notices.len().min(3));
                        let (key, text) = batch.notices[0].key_text();
                        match batch.cmid {
                            Some(cmid) => (
                                cmid,
                                combined_text(&batch.notices.iter().collect::<Vec<_>>()),
                            ),
                            None => (
                                format!("{}{key}", crate::agent_model::PEER_NOTICE_PREFIX),
                                text.to_owned(),
                            ),
                        }
                    })
                    .into_iter()
                    .collect();
                assert_eq!(actor.give(command).await, today, "seed {seed} step {step}");
            }
            // The wave must not outlive this round.
            drop(open);
            for ticket in &tickets {
                ticket.wave.pending.lock().held = None;
            }
        }
        assert_eq!(sizes.len(), 3, "one, two and more at once");
        scenario.finish().await;
    }
}
