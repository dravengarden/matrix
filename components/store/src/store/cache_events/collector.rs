mod passive;
use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::Result;
use serde_json::json;
use tokio::sync::mpsc;

use super::{Attempt, Binding, DAY_MS, Delegation, Store, model};

const CAPACITY: usize = 4096;
const EVIDENCE_DELAY_MS: i64 = 45_000;
static CAPTURE: OnceLock<mpsc::Sender<Capture>> = OnceLock::new();

pub enum Capture {
    Progress {
        binding: Binding,
        at_ms: i64,
        delegated: Delegation,
    },
    Dispatch {
        binding: Binding,
        cmid: Option<String>,
    },
    Handoff {
        binding: Binding,
        cmid: String,
        delegated: Delegation,
    },
    Start {
        binding: Binding,
        turn: String,
        at_ms: i64,
    },
    End {
        binding: Binding,
        turn: String,
        at_ms: i64,
        usage: Option<crate::agent_model::TurnUsage>,
    },
    Request {
        binding: Binding,
        attempt: Box<Attempt>,
    },
}

pub fn enqueue(capture: Capture) {
    if let Some(queue) = CAPTURE.get()
        && queue.try_send(capture).is_err()
    {
        tracing::warn!("dropped planner cache telemetry at collector queue");
    }
}

pub fn run(store: Store) {
    let (tx, rx) = mpsc::channel(CAPACITY);
    if CAPTURE.set(tx).is_ok() {
        tokio::spawn(collect(store, rx));
    }
}

#[derive(Default)]
struct Collector {
    dispatches: HashMap<(String, i32), Dispatch>,
    handoffs: HashMap<(String, i32, String), Handoff>,
    turns: HashMap<(String, i32, String), Turn>,
    progress: HashMap<(String, i32, String), ProgressHistory>,
}

#[derive(Default)]
struct ProgressHistory(VecDeque<(i64, Delegation)>);

impl ProgressHistory {
    fn record(&mut self, time: i64, state: Delegation) {
        let bucket = time.div_euclid(30_000);
        if let Some((previous, delegation)) = self.0.back_mut()
            && *previous >= bucket
        {
            if *previous == bucket && state == Delegation::Progressing {
                *delegation = state;
            }
            return;
        }
        if self.0.len() == 1920 {
            self.0.pop_front();
        }
        self.0.push_back((bucket, state));
    }

    fn at(&self, time: i64) -> Option<Delegation> {
        let bucket = time.div_euclid(30_000);
        self.0
            .iter()
            .rev()
            .find(|(point, _)| *point <= bucket)
            .filter(|(point, _)| *point + 1 >= bucket)
            .map(|(_, state)| *state)
    }
}

struct Handoff {
    owner: String,
    at_ms: i64,
    delegated: Delegation,
}

struct Dispatch {
    owner: String,
    at_ms: i64,
    delegated: Option<Delegation>,
    origin: &'static str,
}

struct Turn {
    binding: Binding,
    started: i64,
    ended: Option<i64>,
    delegated: Option<Delegation>,
    origin: &'static str,
    usage: Option<crate::agent_model::TurnUsage>,
}

async fn collect(store: Store, mut rx: mpsc::Receiver<Capture>) {
    // Here rather than in the first request that needs the events. After an
    // error the next user of the events tries again.
    if let Err(error) = store.cache_events().await {
        tracing::warn!(%error, "cache events of the main database are not copied yet");
    }
    let mut collector = Collector::default();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            message = rx.recv() => {
                let Some(message) = message else { break };
                if let Err(error) = collector.receive(&store, message).await {
                    tracing::warn!(%error, "planner cache telemetry write failed");
                }
            }
            _ = tick.tick() => collector.finish_ready(&store).await,
        }
    }
}

impl Collector {
    async fn receive(&mut self, store: &Store, event: Capture) -> Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        match event {
            Capture::Progress {
                binding,
                at_ms,
                delegated,
            } => {
                if self.progress.len() >= 512 {
                    self.progress.retain(|_, history| {
                        history
                            .0
                            .back()
                            .is_some_and(|(bucket, _)| bucket * 30_000 > now - DAY_MS)
                    });
                }
                let key = (binding.owner, binding.agent_no, binding.session);
                if self.progress.len() < 512 || self.progress.contains_key(&key) {
                    self.progress
                        .entry(key)
                        .or_default()
                        .record(at_ms, delegated);
                }
            }
            Capture::Dispatch { binding, cmid } => {
                self.capture_dispatch(store, binding, cmid, now).await?;
            }
            Capture::Handoff {
                binding,
                cmid,
                delegated,
            } => {
                if self.handoffs.len() >= CAPACITY {
                    self.handoffs.retain(|_, entry| now - entry.at_ms < DAY_MS);
                }
                if self.handoffs.len() < CAPACITY {
                    self.handoffs.insert(
                        (binding.session, binding.agent_no, cmid),
                        Handoff {
                            owner: binding.owner,
                            at_ms: now,
                            delegated,
                        },
                    );
                }
            }
            Capture::Start {
                binding,
                turn,
                at_ms,
            } => {
                self.capture_start(store, binding, turn, at_ms, now).await?;
            }
            Capture::End {
                binding,
                turn,
                at_ms,
                usage,
            } => {
                if let Some(pending) =
                    self.turns
                        .get_mut(&(binding.session.clone(), binding.agent_no, turn))
                    && pending.binding.owner == binding.owner
                    && pending.binding.provider == binding.provider
                    && pending.binding.account == binding.account
                {
                    pending.binding.native = binding.native;
                    pending.ended = Some(at_ms);
                    pending.usage = usage;
                }
            }
            Capture::Request { binding, attempt } => {
                capture_request(store, binding, *attempt, now).await?;
            }
        }
        Ok(())
    }

    async fn capture_dispatch(
        &mut self,
        store: &Store,
        binding: Binding,
        cmid: Option<String>,
        now: i64,
    ) -> Result<()> {
        if self.dispatches.len() >= CAPACITY {
            self.dispatches
                .retain(|_, dispatch| now - dispatch.at_ms < 60_000);
        }
        if self.dispatches.len() >= CAPACITY {
            tracing::warn!("dropped planner cache dispatch at capacity");
            return Ok(());
        }
        let origin = wake_origin(cmid.as_deref());
        let handoff = cmid
            .and_then(|cmid| {
                self.handoffs
                    .remove(&(binding.session.clone(), binding.agent_no, cmid))
            })
            .filter(|handoff| handoff.owner == binding.owner);
        let delegated = if origin == "ordinary" {
            self.active_delegation(store, &binding, now).await?
        } else {
            Some(handoff.map_or(Delegation::Unknown, |entry| entry.delegated))
        };
        self.dispatches.insert(
            (binding.session, binding.agent_no),
            Dispatch {
                owner: binding.owner,
                at_ms: now,
                delegated,
                origin,
            },
        );
        Ok(())
    }

    async fn capture_start(
        &mut self,
        store: &Store,
        binding: Binding,
        turn: String,
        at_ms: i64,
        now: i64,
    ) -> Result<()> {
        if self.turns.len() >= CAPACITY {
            tracing::warn!("dropped planner cache turn at capacity");
            return Ok(());
        }
        let dispatch = self
            .dispatches
            .remove(&(binding.session.clone(), binding.agent_no))
            .filter(|dispatch| dispatch.owner == binding.owner && now - dispatch.at_ms < 600_000);
        let (delegated, origin) = if let Some(dispatch) = dispatch {
            (dispatch.delegated, dispatch.origin)
        } else {
            (
                self.active_delegation(store, &binding, now).await?,
                "unknown",
            )
        };
        self.turns
            .entry((binding.session.clone(), binding.agent_no, turn))
            .or_insert(Turn {
                binding,
                started: at_ms,
                ended: None,
                delegated,
                origin,
                usage: None,
            });
        Ok(())
    }

    async fn active_delegation(
        &self,
        store: &Store,
        binding: &Binding,
        now: i64,
    ) -> Result<Option<Delegation>> {
        if store
            .cache_open_peer_watch(&binding.session, &binding.owner)
            .await?
            || store.cache_open_notified_call(&binding.session).await?
        {
            let observed = self
                .progress
                .get(&(
                    binding.owner.clone(),
                    binding.agent_no,
                    binding.session.clone(),
                ))
                .and_then(|history| history.at(now));
            return Ok(Some(observed.unwrap_or_default()));
        }
        Ok(None)
    }

    async fn finish_ready(&mut self, store: &Store) {
        let now = chrono::Utc::now().timestamp_millis();
        let mut ready = Vec::new();
        self.turns.retain(|(session, agent, id), turn| {
            if turn.ended.is_some_and(|end| now >= end + EVIDENCE_DELAY_MS) {
                ready.push((session.clone(), *agent, id.clone()));
            }
            now - turn.started < DAY_MS || turn.ended.is_some()
        });
        for (session, agent, id) in ready {
            if let Some(turn) = self.turns.remove(&(session, agent, id.clone())) {
                let progress = self.progress.get(&(
                    turn.binding.owner.clone(),
                    turn.binding.agent_no,
                    turn.binding.session.clone(),
                ));
                if let Err(error) = finish_turn(store, &id, turn, progress).await {
                    tracing::warn!(%error, "planner wake telemetry write failed");
                }
            }
        }
    }
}

fn wake_origin(cmid: Option<&str>) -> &'static str {
    match cmid {
        Some(cmid) if crate::agent_model::is_peer_reminder_cmid(cmid) => "peer_reminder",
        Some(cmid) if cmid.starts_with(crate::agent_model::PEER_NOTICE_PREFIX) => "peer_completion",
        Some(cmid) if cmid.starts_with(crate::agent_model::CALL_NOTICE_PREFIX) => {
            "managed_call_notice"
        }
        _ => "ordinary",
    }
}

async fn capture_request(
    store: &Store,
    mut binding: Binding,
    attempt: Attempt,
    now: i64,
) -> Result<()> {
    if !attempt.valid() || attempt.start_ms < now - DAY_MS || attempt.start_ms > now + 60_000 {
        return Ok(());
    }
    binding.native = Some(attempt.native.clone());
    let category = match attempt.role.as_str() {
        "parent" => "attempt",
        "auxiliary" => "aux",
        _ => "other",
    };
    let identity = format!("{category}:{}:{}", attempt.epoch, attempt.id);
    let mut event = binding.event(
        &identity,
        "request_observed",
        attempt.start_ms,
        &serde_json::to_value(&attempt)?,
    );
    event.turn_id = attempt.cowboy_turn;
    capture_observation(store, event).await
}

async fn capture_observation(store: &Store, event: super::CacheEvent) -> Result<()> {
    store.record_cache_events(&[event]).await
}

async fn finish_turn(
    store: &Store,
    id: &str,
    turn: Turn,
    progress: Option<&ProgressHistory>,
) -> Result<()> {
    let end = turn.ended.unwrap_or(turn.started);
    let binding = &turn.binding;
    let first = store.first_cache_request(binding, id).await?;
    let mut events = Vec::new();
    if first.is_none() {
        events.push(binding.event(&format!("turn:{id}"), "request_observed", end,
            &json!({"source":"turn_end","usage":turn.usage,"start_ms":null,"write_5m":null,"write_1h":null})));
    }
    if let Some(delegated) = turn.delegated {
        let wake = wake_events(
            store,
            id,
            binding,
            first.as_ref(),
            delegated,
            turn.origin,
            end,
            progress,
        )
        .await?;
        events.extend(wake);
    }
    if !events.is_empty() {
        store.record_cache_events(&events).await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn wake_events(
    store: &Store,
    id: &str,
    binding: &Binding,
    first: Option<&Attempt>,
    delegated: Delegation,
    origin: &'static str,
    end: i64,
    progress: Option<&ProgressHistory>,
) -> Result<Vec<super::CacheEvent>> {
    let prior = if let Some(first) = first {
        store
            .previous_cache_request(binding, first.start_ms)
            .await?
    } else {
        None
    };
    let pair = prior.as_ref().zip(first);
    let causes = if let Some((prior, next)) = pair {
        let mut causes = model::invalidations(prior, next);
        if store.auxiliary_cache_activity(binding, prior, next).await? {
            causes.push("intervening_auxiliary_request");
        }
        Some(causes)
    } else {
        None
    };
    let classification = pair.map_or("ambiguous", |(prior, next)| model::classify(prior, next));
    let gap = pair.map(|(prior, next)| next.start_ms - prior.start_ms);
    let retention = if let Some((prior, _)) = pair {
        store.cache_retention_for_request(binding, prior).await?
    } else {
        None
    };
    let wake_at = first.map_or(end, |request| request.start_ms);
    let mut events = vec![binding.event(
        id,
        "wake_classified",
        wake_at,
        &json!({"class":classification,"gap_ms":gap,"context_tokens":binding.context,
            "delegated":delegated,"wake_origin":origin,"invalidations":causes,
            "route":first.map(|r| &r.route),"first_request_id":first.map(|r| &r.id),
            "prior_request_id":prior.as_ref().map(|r| &r.id),"retention_ms":retention}),
    )];
    let mut shadow = pair.map_or_else(
        || json!({"shadow":true,"would_send":null,"reason":"request_evidence_unknown"}),
        |(prior, next)| {
            model::shadow(
                prior,
                next,
                retention,
                |due| progress.and_then(|history| history.at(due)),
                causes.as_ref().is_some_and(Vec::is_empty),
                classification,
            )
        },
    );
    shadow["route"] = json!(first.map(|r| &r.route));
    events.push(binding.event(id, "shadow_chain", wake_at, &shadow));
    if let Some((_, next)) = pair
        && classification != "ambiguous"
        && causes.as_ref().is_some_and(Vec::is_empty)
    {
        events.push(binding.event(
            id,
            "ttl_observation",
            wake_at,
            &json!({
                "class":classification,"gap_ms":gap,"retention_ms":retention,"route":next.route,
            }),
        ));
    }
    Ok(events)
}

#[cfg(test)]
#[tokio::test]
async fn delayed_turn_finalization_uses_the_original_binding() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().to_owned())
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let id = "delayed-turn";
    let mut meta = crate::store::fixtures::session(id);
    meta.owner_user_id = Some("owner".into());
    // The fixture has no user row; the collector binding only needs an owner
    // for telemetry, which intentionally has no session or owner foreign key.
    store
        .insert_session(&crate::store::fixtures::session(id))
        .await
        .unwrap();
    let binding = Binding::from_meta(meta).unwrap();
    let stamp = chrono::Utc::now().timestamp_millis() - EVIDENCE_DELAY_MS - 1_000;
    let mut collector = Collector::default();
    collector
        .receive(
            &store,
            Capture::Start {
                binding: binding.clone(),
                turn: "old-turn".into(),
                at_ms: stamp,
            },
        )
        .await
        .unwrap();
    collector
        .receive(
            &store,
            Capture::End {
                binding,
                turn: "old-turn".into(),
                at_ms: stamp,
                usage: None,
            },
        )
        .await
        .unwrap();
    crate::store::fixtures::advance_agent(&store, id, 2, "codex", "default", None).await;
    collector.finish_ready(&store).await;
    let facts = store
        .heartbeat_events("owner", Some(id), stamp, stamp)
        .await
        .unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].agent_no, 1);
}
