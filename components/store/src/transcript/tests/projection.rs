//! The projection as the Hub uses it, from the rows it holds, and as the
//! transcript record does, from its saved state.

use std::collections::{BTreeMap, HashMap, VecDeque};

use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};
use serde_json::{Value, json};

use super::crash::{change, observed};
use super::{legacy_projection as legacy, text, turn_end};
use crate::agent_model::{Event, Status};
use crate::model::Envelope;
use crate::persistence::blocks::OpenKind;
use crate::persistence::blocks_tests::generator::random_event;
use crate::persistence::{EventReducer, compact_inbound_event, persisted_event_payload};
use crate::prompt_origin::DeliveryOrigin;
use crate::transcript::projection::{
    ActiveEcho, Context, Dropped, HeldRows, History as _, Incoming, Projected, ProjectionState,
    SubagentEnding, UNKNOWN_ECHO_BLOCKS, historical_turn_end, project, subagent_child,
};
use crate::transcript::record::DecisionKind;
use crate::transcript::writer::{HubChange, Observed};
use crate::transcript_anchors::{SUBAGENT_UPDATE, SnapshotMark, mark_of};

pub fn origin(rng: &mut StdRng) -> DeliveryOrigin {
    if rng.gen_bool(0.6) {
        DeliveryOrigin::Owner
    } else {
        DeliveryOrigin::cowboy("schedule")
    }
}

/// One block of a prompt. A linked preamble may come back as a replay.
pub fn prompt(rng: &mut StdRng) -> Event {
    let blocks = [
        "<system-reminder>\nLinked Matrix sessions: []\n</system-reminder>",
        "ask",
        "more",
    ];
    let text = *blocks.choose(rng).unwrap();
    let mut update = json!({"sessionUpdate": "user_message_chunk",
        "content": {"type": "text", "text": text}});
    if rng.gen_bool(0.1) {
        update["promptOrigin"] = json!({"actor": "agent", "source": "runtime"});
    }
    Event::Update { update }
}

/// The echo of a dispatched prompt whose first block is a linked preamble, and
/// the provider's own copy of it, which an older worker sends as well.
pub fn linked_exchange(rng: &mut StdRng) -> Vec<(Event, Option<String>)> {
    let preamble = "<system-reminder>\nLinked Matrix sessions: []\n</system-reminder>";
    let mut events = vec![
        (block(preamble), Some("c0".to_owned())),
        (block("ask"), None),
    ];
    if rng.gen_bool(0.3) {
        let update = json!({"sessionUpdate": "current_mode_update", "currentModeId": "m"});
        events.push((Event::Update { update }, None));
    }
    events.push((block(preamble), None));
    let second = if rng.gen_bool(0.8) { "ask" } else { "other" };
    events.push((block(second), None));
    events
}

pub fn subagent(rng: &mut StdRng) -> Event {
    let mut one_of = |items: &[&'static str]| *items.choose(rng).unwrap();
    let (child, state) = (one_of(&["c0", "c1"]), one_of(&["running", "idle"]));
    let incarnation = one_of(&["i0", "i0", "i1"]);
    let (revision, summary) = (rng.gen_range(1..8), rng.gen_range(0..3));
    Event::Update {
        update: json!({"sessionUpdate": SUBAGENT_UPDATE, "sessionId": child,
            "incarnation": incarnation, "state": state,
            "revision": revision, "summary": summary}),
    }
}

/// What the Hub does with each event today, from the rows it holds. Every
/// event also goes through the original projection, which must agree.
#[derive(Default)]
pub struct HubModel {
    pub next_seq: u64,
    /// The first sequence since a clear.
    pub starts_at: u64,
    /// How often an event was dropped, by reason.
    pub drops: BTreeMap<String, u64>,
    original: legacy::Session,
    log: Vec<Envelope>,
    reducer: EventReducer,
    active_turn: Option<String>,
    echo: Option<ActiveEcho>,
    armed: HashMap<String, (DeliveryOrigin, usize)>,
    order: VecDeque<String>,
    marks: BTreeMap<String, SnapshotMark>,
}

impl HubModel {
    pub fn rows(&self) -> BTreeMap<u64, String> {
        let payload = |row| persisted_event_payload(row).unwrap().to_string();
        self.log.iter().map(|row| (row.seq, payload(row))).collect()
    }

    pub fn worker(&mut self, item: Observed) {
        match item {
            Observed::Decision(DecisionKind::TurnStarted { turn_id: turn, .. }) => {
                if self.active_turn.as_deref() != Some(&turn) {
                    self.echo = None;
                    self.original.active_echo = None;
                }
                self.active_turn = Some(turn);
            }
            Observed::Decision(_) => {}
            Observed::Event { event, cmid, turn } => {
                let incoming = Incoming {
                    event: event.clone(),
                    cmid,
                    from_worker: true,
                    turn: turn.clone(),
                };
                let dropped = self.push(incoming, None).err();
                if let (
                    Some(Dropped::OtherTurn),
                    Some(turn),
                    Event::TurnEnd { stop_reason, usage },
                ) = (dropped, turn, event)
                {
                    let event = historical_turn_end(&turn, &stop_reason, usage);
                    let incoming = Incoming {
                        event,
                        cmid: None,
                        from_worker: false,
                        turn: None,
                    };
                    self.push(incoming, None).unwrap();
                }
            }
        }
    }

    pub fn change(&mut self, change: HubChange) {
        match change {
            HubChange::Row {
                event,
                cmid,
                origin,
            } => {
                let incoming = Incoming {
                    event,
                    cmid,
                    from_worker: false,
                    turn: None,
                };
                let _ = self.push(incoming, origin);
            }
            HubChange::Dispatch {
                cmid,
                origin,
                blocks,
            } => {
                match self.armed.get_mut(&cmid) {
                    Some((armed, count)) if *armed == origin => *count = (*count).max(blocks),
                    Some(_) => {}
                    None => {
                        self.order.push_back(cmid.clone());
                        self.armed.insert(cmid, (origin, blocks));
                    }
                }
                self.original.pending_echoes.clone_from(&self.armed);
            }
            HubChange::Withdraw { cmid } => {
                self.armed.remove(&cmid);
                self.order.retain(|seen| *seen != cmid);
                self.original.pending_echoes.clone_from(&self.armed);
            }
            HubChange::Freeze { before_seq, .. } => {
                self.reducer.set_freeze_floor("s", before_seq);
                self.original.reducer.set_freeze_floor("s", before_seq);
            }
            HubChange::Clear => {
                self.reducer.clear_session("s");
                self.log.clear();
                self.marks.clear();
                self.echo = None;
                self.starts_at = self.next_seq;
                self.original.reducer.clear_session("s");
                self.original.log.clear();
                self.original.marks.clear();
                self.original.active_echo = None;
            }
        }
    }

    /// A Controller restart: the Hub warms only the newest rows and arms the
    /// prompts on their way again, without their number of blocks.
    pub fn restart(&mut self, keep: usize) {
        for log in [&mut self.log, &mut self.original.log] {
            log.drain(..log.len().saturating_sub(keep));
        }
        self.echo = None;
        self.original.active_echo = None;
        for (_, blocks) in self.armed.values_mut() {
            *blocks = UNKNOWN_ECHO_BLOCKS;
        }
        self.original.pending_echoes.clone_from(&self.armed);
    }

    /// Bring the Hub to a moment at which a session may move, after `late`
    /// output that belongs to no turn, and say which rows are still open.
    pub fn settle(&mut self, late: Vec<Event>) -> Vec<(u64, OpenKind)> {
        self.armed.clear();
        self.order.clear();
        self.original.pending_echoes.clear();
        self.worker(turn_end().into());
        for event in late {
            self.worker(event.into());
        }
        assert!(self.active_turn.is_none() && self.echo.is_none());
        self.reducer.open_rows("s")
    }

    /// Both projections hold the same rows and wait for the same echoes.
    pub fn check(&self) {
        let rows = |log: &[Envelope]| serde_json::to_value(log).unwrap();
        assert_eq!(rows(&self.log), rows(&self.original.log));
        assert_eq!(self.armed, self.original.pending_echoes);
        assert_eq!(self.marks, self.original.marks);
    }

    fn push(
        &mut self,
        mut incoming: Incoming,
        dispatched: Option<DeliveryOrigin>,
    ) -> Result<(), Dropped> {
        self.original.active_turn_id.clone_from(&self.active_turn);
        self.original.dispatched_origins = incoming
            .cmid
            .clone()
            .zip(dispatched.clone())
            .into_iter()
            .collect();
        let original = self.original.push(
            incoming.event.clone(),
            incoming.cmid.clone(),
            incoming.from_worker,
            incoming.turn.as_deref(),
        );
        compact_inbound_event(&mut incoming.event);
        let child = subagent_child(&incoming.event).map(str::to_owned);
        let result = project(
            &HeldRows(&self.log),
            &mut self.echo,
            |cmid| self.armed.remove(cmid),
            Context {
                seq: self.next_seq,
                active_turn: self.active_turn.as_deref(),
                dispatched,
                snapshot: child.as_ref().and_then(|child| self.marks.get(child)),
            },
            incoming,
        );
        assert_eq!(original, result.is_ok().then_some(self.next_seq));
        let Projected {
            event,
            cmid,
            snapshot,
        } = match result {
            Ok(projected) => projected,
            Err(dropped) => {
                *self.drops.entry(format!("{dropped:?}")).or_default() += 1;
                return Err(dropped);
            }
        };
        if let Some(snapshot) = snapshot {
            self.marks.insert(snapshot.child, snapshot.mark);
        }
        // `set_status` and `complete_turn_for` retire the running turn.
        match &event {
            Event::TurnEnd { .. } => self.active_turn = None,
            Event::Lifecycle { status, .. } => {
                let was = HeldRows(&self.log).phase().map(|(status, _)| status);
                if matches!(
                    status,
                    Status::Exited | Status::Crashed | Status::Interrupted
                ) || (*status == Status::Running && was == Some(Status::Busy))
                {
                    self.active_turn = None;
                }
            }
            _ => {}
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let row = self.reducer.reduce(Envelope {
            session_id: "s".to_owned(),
            seq,
            event,
            cmid,
        });
        if let Some(row) = row {
            // A replaced row can be far back; the original changed the same one.
            let held = &self.original.log;
            let index = held.binary_search_by_key(&row.seq, |held| held.seq);
            if let Ok(index) = index {
                assert_eq!(
                    serde_json::to_value(&row).unwrap(),
                    serde_json::to_value(&held[index]).unwrap()
                );
            }
            match self.log.binary_search_by_key(&row.seq, |held| held.seq) {
                Ok(index) => self.log[index] = row,
                Err(_) if row.seq == seq => {
                    assert!(index.is_ok());
                    self.log.push(row);
                }
                // The Hub no longer holds the row.
                Err(_) => assert!(index.is_err()),
            }
        }
        Ok(())
    }
}

/// Random histories with what a reconnect and a restart do to them: the worker
/// sends its last events again, and the Hub forgets the echo and old rows.
#[test]
fn the_projection_writes_the_same_rows_as_the_original() {
    let mut drops = BTreeMap::<String, u64>::new();
    let (mut inputs, mut replayed, mut restarts) = (0u64, 0, 0);
    for seed in 0..3_000 {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut hub = HubModel::default();
        let mut sent = Vec::<Observed>::new();
        for index in 0..rng.gen_range(1..150) {
            match rng.gen_range(0..100) {
                0..=1 => {
                    restarts += 1;
                    hub.restart(rng.gen_range(0..20));
                }
                2..=5 => {
                    let again = sent.len().saturating_sub(rng.gen_range(1..12));
                    for item in sent[again..].iter().cloned() {
                        replayed += 1;
                        hub.worker(item);
                    }
                }
                6..=8 => {
                    hub.change(HubChange::Dispatch {
                        cmid: "c0".to_owned(),
                        origin: origin(&mut rng),
                        blocks: 2,
                    });
                    for (event, cmid) in linked_exchange(&mut rng) {
                        let turn = None;
                        hub.worker(Observed::Event { event, cmid, turn });
                    }
                }
                9..=24 => {
                    let change = change(&mut rng, &hub, index);
                    hub.change(change);
                }
                _ => {
                    let item = observed(&mut rng);
                    sent.push(item.clone());
                    hub.worker(item);
                }
            }
            inputs += 1;
        }
        hub.check();
        for (reason, count) in hub.drops {
            *drops.entry(reason).or_default() += count;
        }
    }
    println!("{inputs} inputs, {replayed} replayed, {restarts} restarts, dropped {drops:?}");
    assert!(inputs > 200_000 && replayed > 20_000 && restarts > 2_000);
    for reason in [
        "OtherTurn",
        "RepeatedPhase",
        "DuplicateSnapshot",
        "StaleSnapshot",
        "PromptReplay",
        "AlreadyAnswered",
    ] {
        assert!(drops.get(reason) > Some(&100), "{reason}: {drops:?}");
    }
}

struct Saved {
    state: ProjectionState,
    next_seq: u64,
}

impl Saved {
    fn worker(&mut self, event: Event, cmid: Option<&str>) -> Result<Value, Dropped> {
        self.push(event, cmid, true, None)
    }

    fn push(
        &mut self,
        event: Event,
        cmid: Option<&str>,
        from_worker: bool,
        dispatched: Option<DeliveryOrigin>,
    ) -> Result<Value, Dropped> {
        let incoming = Incoming {
            event,
            cmid: cmid.map(str::to_owned),
            from_worker,
            turn: None,
        };
        let projected = self
            .state
            .project(self.next_seq, None, dispatched, incoming)?;
        self.next_seq += 1;
        self.state.applied(&projected.event, true);
        let mut row = serde_json::to_value(&projected.event).unwrap();
        row["cmid"] = json!(projected.cmid);
        Ok(row)
    }
}

fn saved() -> Saved {
    Saved {
        state: ProjectionState::default(),
        next_seq: 0,
    }
}

fn block(text: &str) -> Event {
    Event::Update {
        update: json!({"sessionUpdate": "user_message_chunk",
            "content": {"type": "text", "text": text}}),
    }
}

/// `source` of the origin that the row shows.
fn shown(row: &Value) -> &str {
    row["update"]["promptOrigin"]["source"].as_str().unwrap()
}

#[test]
fn only_a_dispatched_prompt_is_shown_as_the_owners() {
    let mut session = saved();
    session.state.arm("c", DeliveryOrigin::Owner, 2);
    let first = session.worker(block("one"), Some("c")).unwrap();
    assert_eq!((shown(&first), &first["cmid"]), ("composer", &json!("c")));
    let second = session.worker(block("two"), None).unwrap();
    assert_eq!(shown(&second), "composer");
    // Neither a third block nor the same prompt again is the owner's.
    for cmid in [None, Some("c")] {
        let forged = session.worker(block("three"), cmid).unwrap();
        assert_eq!(shown(&forged), "unverified_worker");
        assert_eq!(forged["cmid"], Value::Null);
    }
    session.state.arm("d", DeliveryOrigin::Owner, 1);
    session.state.disarm("d");
    let withdrawn = session.worker(block("four"), Some("d")).unwrap();
    assert_eq!(shown(&withdrawn), "unverified_worker");
}

#[test]
fn an_answer_is_a_duplicate_only_until_the_id_is_asked_again() {
    let mut session = saved();
    let ask = || Event::PermissionRequest {
        request_id: "1".to_owned(),
        tool_call: json!({}),
        options: json!([]),
    };
    let answer = || Event::PermissionResolved {
        request_id: "1".to_owned(),
        option_id: None,
    };
    for _ in 0..2 {
        session.worker(ask(), None).unwrap();
        session.worker(answer(), None).unwrap();
        let again = session.worker(answer(), None);
        assert_eq!(again.unwrap_err(), Dropped::AlreadyAnswered);
    }
}

#[test]
fn a_live_phase_is_one_row_until_the_turn_ends() {
    let mut session = saved();
    let busy = || Event::Lifecycle {
        status: Status::Busy,
        detail: None,
    };
    session.worker(busy(), None).unwrap();
    session.worker(text("a"), None).unwrap();
    let repeated = session.worker(busy(), None);
    assert_eq!(repeated.unwrap_err(), Dropped::RepeatedPhase);
    session.worker(turn_end(), None).unwrap();
    session.worker(busy(), None).unwrap();
}

#[test]
fn a_late_end_of_another_turn_ends_nothing() {
    let mut state = ProjectionState::default();
    state.turn_started("new");
    let end = |turn: &str| Incoming {
        event: turn_end(),
        cmid: None,
        from_worker: true,
        turn: Some(turn.to_owned()),
    };
    let late = state.project(0, None, None, end("old")).unwrap();
    let Event::Update { update } = &late.event else {
        panic!("a late end is a historical row");
    };
    assert_eq!(update["turnId"], "old");
    state.applied(&late.event, true);
    let current = state.project(1, None, None, end("new")).unwrap();
    assert!(matches!(current.event, Event::TurnEnd { .. }));
}

#[test]
fn an_ended_subagent_keeps_the_identity_of_its_end() {
    let snapshot = |state: &str, revision: u64| Event::Update {
        update: json!({"sessionUpdate": SUBAGENT_UPDATE, "sessionId": "c",
            "incarnation": "i", "state": state, "revision": revision}),
    };
    let mut state = ProjectionState::default();
    let mut mark: Option<SnapshotMark> = None;
    let mut push = |seq, event| {
        let incoming = Incoming {
            event,
            cmid: None,
            from_worker: true,
            turn: None,
        };
        let projected = state.project(seq, mark.as_ref(), None, incoming)?;
        let Event::Update { update } = &projected.event else {
            unreachable!();
        };
        // The mark read back from the row is the one that was decided.
        let snapshot = projected.snapshot.clone().unwrap();
        assert_eq!(mark_of(update), snapshot.mark);
        mark = Some(snapshot.mark);
        Ok(snapshot.ending)
    };
    let first = SubagentEnding::Working {
        first_snapshot: true,
        after_idle: false,
    };
    assert_eq!(push(4, snapshot("running", 1)), Ok(first));
    assert_eq!(push(5, snapshot("idle", 2)), Ok(SubagentEnding::Ended(5)));
    let later = push(6, snapshot("idle", 3));
    assert_eq!(later, Ok(SubagentEnding::AlreadyEnded(Some(5))));
    assert_eq!(
        push(7, snapshot("idle", 3)),
        Err(Dropped::DuplicateSnapshot)
    );
    assert_eq!(push(8, snapshot("idle", 2)), Err(Dropped::StaleSnapshot));
}

/// The saved state answers like the rows in memory, also after it was stored
/// and loaded at any point.
#[test]
fn the_saved_state_decides_like_the_held_rows() {
    let mut drops: HashMap<String, u32> = HashMap::new();
    for seed in 0..4_000 {
        let mut rng = StdRng::seed_from_u64(seed);
        let (mut log, mut echo) = (Vec::<Envelope>::new(), None);
        let mut state = ProjectionState::default();
        let mut exchange = VecDeque::new();
        for seq in 0..rng.gen_range(1..60) {
            if exchange.is_empty() && rng.gen_bool(0.05) {
                exchange.extend(linked_exchange(&mut rng));
            }
            let event = if rng.gen_bool(0.4) {
                prompt(&mut rng)
            } else {
                random_event(&mut rng)
            };
            let cmid = rng.gen_bool(0.4).then(|| "c0".to_owned());
            let armed = rng.gen_bool(0.3).then(|| (origin(&mut rng), 3));
            let (event, cmid, armed) = match exchange.pop_front() {
                Some((event, cmid)) => {
                    let armed = cmid.as_ref().map(|_| (DeliveryOrigin::Owner, 2));
                    (event, cmid, armed)
                }
                None => (event, cmid, armed),
            };
            if let Some((origin, blocks)) = armed.clone() {
                state.disarm("c0");
                state.arm("c0", origin, blocks);
            } else {
                state.disarm("c0");
            }
            if rng.gen_bool(0.3) {
                let stored = serde_json::to_string(&state).unwrap();
                state = serde_json::from_str(&stored).unwrap();
            }
            let incoming = Incoming {
                event,
                cmid,
                from_worker: rng.gen_bool(0.8),
                turn: None,
            };
            let context = Context {
                seq,
                ..Context::default()
            };
            let held = project(
                &HeldRows(&log),
                &mut echo,
                |_| armed,
                context,
                incoming.clone(),
            );
            let saved = state.project(seq, None, None, incoming);
            match (held, saved) {
                (Ok(held), Ok(saved)) => {
                    let shape = |row: &Projected| {
                        (
                            serde_json::to_value(&row.event).unwrap(),
                            row.cmid.clone(),
                            row.snapshot.clone(),
                        )
                    };
                    assert_eq!(shape(&held), shape(&saved), "seed {seed} seq {seq}");
                    state.applied(&saved.event, true);
                    log.push(Envelope {
                        session_id: "s".to_owned(),
                        seq,
                        event: held.event,
                        cmid: held.cmid,
                    });
                }
                (Err(held), Err(saved)) => {
                    assert_eq!(held, saved, "seed {seed} seq {seq}");
                    *drops.entry(format!("{held:?}")).or_default() += 1;
                }
                other => panic!("seed {seed} seq {seq}: {other:?}"),
            }
        }
    }
    println!("{drops:?}");
    for reason in ["RepeatedPhase", "PromptReplay", "AlreadyAnswered"] {
        assert!(
            drops.get(reason).is_some_and(|count| *count > 20),
            "{drops:?}"
        );
    }
}
