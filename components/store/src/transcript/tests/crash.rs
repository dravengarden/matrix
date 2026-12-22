//! Property: however a session's history is split into commits, failed commits,
//! crashes and resumes, the stored record ends the same as without any crash.
//!
//! A simulated worker keeps every event until its acknowledgement arrives and
//! replays the rest after a crash. A simulated Controller caller repeats each
//! operation it did not see become durable. Both only know what a real one
//! would know.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use rand::{Rng, SeedableRng, rngs::StdRng};
use serde_json::{Value, json};

use super::projection::{HubModel, linked_exchange, origin, prompt, subagent};
use super::{Fault, TestRecord};
use crate::agent_model::Event;
use crate::persistence::blocks_tests::generator::random_event;
use crate::transcript::position::{Arrival, SkipReason};
use crate::transcript::record::{DecisionKind, Reader, TranscriptRecord as _};
use crate::transcript::sqlite::{self, LARGE_ROW};
use crate::transcript::writer::{
    HubChange, MachineOutcome, Observed, Reading, TranscriptWriter, WriterPolicy,
};

const CASES: u64 = 400;
const SESSIONS: [&str; 2] = ["a", "b"];

#[derive(Debug, Clone)]
enum Entry {
    Machine {
        epoch: String,
        seq: u64,
        reading: Reading,
    },
    Hub {
        op: String,
        change: HubChange,
    },
}

type Rows = BTreeMap<u64, String>;

/// One session's history in its only order, and what today's Hub makes of it.
struct Script {
    entries: Vec<Entry>,
    rows: Rows,
    /// What each fork saw at the moment it was made.
    forks: BTreeMap<String, Rows>,
}

/// Now and then a text or a tool call that is stored as an Object.
fn event(rng: &mut StdRng) -> Event {
    match rng.gen_range(0..1000) {
        0..=969 => random_event(rng),
        970..=984 => {
            let name = format!("{:064x}.png", rng.gen_range(0..3));
            let image = json!({"type": "image", "url": format!("/api/artifacts/{name}")});
            Event::Update {
                update: json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1",
                    "content": [{"type": "content", "content": image}]}),
            }
        }
        985..=992 => {
            super::text(&"x".repeat(LARGE_ROW * rng.gen_range(1..5) + rng.gen_range(0..10)))
        }
        _ => Event::Update {
            update: json!({"sessionUpdate": "tool_call", "toolCallId": "t1",
                "status": if rng.gen_bool(0.5) { "completed" } else { "pending" },
                "title": "x".repeat(LARGE_ROW)}),
        },
    }
}

fn cmid(rng: &mut StdRng) -> String {
    format!("c{}", rng.gen_range(0..4))
}

/// What one worker event says. Prompts, turns and repeated reports are frequent
/// here, because the projection decides them.
pub fn observed(rng: &mut StdRng) -> Observed {
    match rng.gen_range(0..100) {
        0..=14 => Observed::Event {
            event: prompt(rng),
            cmid: rng.gen_bool(0.6).then(|| cmid(rng)),
            turn: None,
        },
        15..=19 => super::turn_started(&format!("turn-{}", rng.gen_range(0..3))),
        20..=24 => Observed::Event {
            event: super::turn_end(),
            cmid: None,
            turn: Some(format!("turn-{}", rng.gen_range(0..3))),
        },
        25..=32 => subagent(rng).into(),
        33..=37 => contract_event(rng).into(),
        38..=40 => Event::Update {
            // A card is the Controller's own; a worker cannot send one.
            update: json!({"sessionUpdate": "notice", "title": "card",
                "_cowboy": {"doc_card": {"id": 1}, "other": 1}}),
        }
        .into(),
        41..=42 => Observed::Decision(undelivered(rng)),
        43 => Observed::Decision(DecisionKind::NativeId {
            agent_session_id: format!("native-{}", rng.gen_range(0..3)),
            materialized: rng.gen_bool(0.5),
        }),
        _ => event(rng).into(),
    }
}

fn undelivered(rng: &mut StdRng) -> DecisionKind {
    DecisionKind::PromptUndelivered {
        command_id: "command".to_owned(),
        cmid: Some(cmid(rng)),
        // Now and then with an image, which makes it an Object.
        content: vec![json!("y".repeat([9, LARGE_ROW][rng.gen_range(0..2)]))],
        error: "not sent".to_owned(),
    }
}

/// One of the examples that hold the web protocol to these types: every kind of
/// event, with all its fields.
fn contract_event(rng: &mut StdRng) -> Event {
    static EXAMPLES: LazyLock<Vec<Event>> = LazyLock::new(|| {
        let examples = include_str!("../../../../../contracts/protocol/event.json");
        let examples: Vec<Value> = serde_json::from_str(examples).unwrap();
        let events = examples.into_iter().map(|mut one| one["value"].take());
        events
            .map(|one| serde_json::from_value(one).unwrap())
            .collect()
    });
    EXAMPLES[rng.gen_range(0..EXAMPLES.len())].clone()
}

/// A change by the Controller. A freeze has to name a sequence that exists.
pub fn change(rng: &mut StdRng, hub: &HubModel, index: usize) -> HubChange {
    match rng.gen_range(0..20) {
        0..=1 => HubChange::Clear,
        2..=4 => HubChange::Freeze {
            before_seq: rng.gen_range(hub.starts_at..=hub.next_seq),
            fork_id: format!("fork-{index}"),
        },
        5..=9 => HubChange::Dispatch {
            cmid: cmid(rng),
            origin: origin(rng),
            blocks: rng.gen_range(1..4),
        },
        10 => HubChange::Withdraw { cmid: cmid(rng) },
        11..=13 => HubChange::Row {
            event: prompt(rng),
            cmid: Some(cmid(rng)),
            origin: rng.gen_bool(0.5).then(|| origin(rng)),
        },
        _ => HubChange::Row {
            event: event(rng),
            cmid: rng.gen_bool(0.5).then(|| format!("h-{index}")),
            origin: None,
        },
    }
}

/// Writes a [`Script`] together with the model of today's Hub.
#[derive(Default)]
struct Recorder {
    hub: HubModel,
    entries: Vec<Entry>,
    forks: BTreeMap<String, Rows>,
}

impl Recorder {
    fn machine(&mut self, epoch: String, seq: u64, reading: Reading) {
        if let Reading::Observed(observed) = &reading {
            for item in observed.clone() {
                self.hub.worker(item);
            }
        }
        self.entries.push(Entry::Machine {
            epoch,
            seq,
            reading,
        });
    }

    fn change(&mut self, change: HubChange) {
        self.hub.change(change.clone());
        if let HubChange::Freeze {
            before_seq,
            fork_id,
        } = &change
        {
            let seen = self.hub.rows().into_iter();
            let seen = seen.filter(|(seq, _)| seq < before_seq);
            self.forks.insert(fork_id.clone(), seen.collect());
        }
        let op = format!("op-{}", self.entries.len());
        self.entries.push(Entry::Hub { op, change });
    }

    fn finish(self) -> Script {
        self.hub.check();
        Script {
            entries: self.entries,
            rows: self.hub.rows(),
            forks: self.forks,
        }
    }
}

fn script(rng: &mut StdRng) -> Script {
    let mut script = Recorder::default();
    let (mut epoch, mut seq) = (0, 0);
    for index in 0..rng.gen_range(1..70) {
        let roll = rng.gen_range(0..100);
        if roll < 20 {
            let change = change(rng, &script.hub, index);
            script.change(change);
            continue;
        }
        if roll < 23 {
            script.change(HubChange::Dispatch {
                cmid: "c0".to_owned(),
                origin: origin(rng),
                blocks: 2,
            });
            for (event, cmid) in linked_exchange(rng) {
                seq += 1;
                let turn = None;
                let observed = vec![Observed::Event { event, cmid, turn }];
                script.machine(format!("w{epoch}"), seq, observed.into());
            }
            continue;
        }
        if roll < 26 {
            epoch += 1;
            seq = 0;
        }
        seq += 1;
        if rng.gen_bool(0.05) {
            let reasons = [SkipReason::Refused, SkipReason::RetriesExhausted];
            let returned = rng.gen_bool(0.2).then(|| undelivered(rng));
            let discarded = Reading::Discarded {
                reason: reasons[usize::from(rng.gen_bool(0.2))],
                decisions: returned.into_iter().collect(),
            };
            script.machine(format!("w{epoch}"), seq, discarded);
            continue;
        }
        // Most worker events become one transcript event.
        let count = *[0, 1, 1, 1, 1, 1, 2].get(rng.gen_range(0..7)).unwrap();
        let observed: Vec<_> = (0..count).map(|_| observed(rng)).collect();
        script.machine(format!("w{epoch}"), seq, observed.into());
    }
    script.finish()
}

/// The worker and the callers of one session.
struct Source {
    script: Vec<Entry>,
    next: usize,
    /// Worker events up to here were acknowledged, by epoch.
    acknowledged: BTreeMap<String, u64>,
    durable_ops: HashSet<String>,
    seen_on_connection: HashSet<String>,
}

impl Source {
    fn new(script: Vec<Entry>) -> Self {
        Self {
            script,
            next: 0,
            acknowledged: BTreeMap::new(),
            durable_ops: HashSet::new(),
            seen_on_connection: HashSet::new(),
        }
    }

    fn done(&self) -> bool {
        self.next == self.script.len()
    }

    /// Whether the sender still has to deliver this entry after a crash.
    fn retained(&self, entry: &Entry) -> bool {
        match entry {
            Entry::Machine { epoch, seq, .. } => {
                self.acknowledged.get(epoch).is_none_or(|acked| seq > acked)
            }
            Entry::Hub { op, .. } => !self.durable_ops.contains(op),
        }
    }

    fn crash(&mut self) {
        self.next = 0;
        self.seen_on_connection.clear();
    }

    fn feed(&mut self, session: &str, writer: &mut TranscriptWriter, now: i64) {
        let entry = self.script[self.next].clone();
        self.next += 1;
        if !self.retained(&entry) {
            return;
        }
        match entry {
            Entry::Machine {
                epoch,
                seq,
                reading,
            } => {
                let arrival = if self.seen_on_connection.insert(epoch.clone()) {
                    Arrival::First
                } else {
                    Arrival::Later
                };
                let outcome = writer
                    .machine(session, (&epoch, seq), arrival, now, || Ok(reading))
                    .unwrap();
                assert!(matches!(
                    outcome,
                    MachineOutcome::Applied { .. } | MachineOutcome::Repeated
                ));
            }
            Entry::Hub { op, change } => {
                writer.hub(session, &op, change, now).unwrap();
            }
        }
    }
}

fn open_all(writer: &mut TranscriptWriter, record: &mut TestRecord) {
    for session in SESSIONS {
        let stored = record.load(session).unwrap().unwrap_or_default();
        writer.open(session, stored).unwrap();
    }
}

#[derive(Debug, Default)]
struct Counts {
    crashes: u64,
    mid_history: u64,
    failures: u64,
    lost_replies: u64,
    lost_acks: u64,
}

/// Both ways to store the scripts end in the same record, and it holds what
/// today's Hub shows.
fn check(scripts: &[Script; 2], rng: &mut StdRng, counts: &mut Counts) -> TestRecord {
    let reference = run(scripts, rng, false, counts);
    let mut crashed = run(scripts, rng, true, counts);
    // Decisions and operations keep their order within a session.
    assert_eq!(reference.dump(), crashed.dump());
    for (session, script) in SESSIONS.iter().zip(scripts) {
        assert_eq!(
            crashed.page(session, Reader::Session),
            script.rows,
            "today's Hub keeps other rows"
        );
    }
    crashed
}

fn run(scripts: &[Script; 2], rng: &mut StdRng, faulty: bool, counts: &mut Counts) -> TestRecord {
    let mut record = TestRecord::new();
    let policy = WriterPolicy {
        commit_bytes: [1, 2_000, 20_000, 1024 * 1024][rng.gen_range(0..4)],
        ..WriterPolicy::default()
    };
    let mut writer = TranscriptWriter::new(policy);
    open_all(&mut writer, &mut record);
    let mut sources = scripts
        .each_ref()
        .map(|script| Source::new(script.entries.clone()));
    let mut now = 0;
    loop {
        let index = rng.gen_range(0..2);
        if !sources[index].done() {
            sources[index].feed(SESSIONS[index], &mut writer, now);
        }
        let done = sources.iter().all(Source::done);
        now += rng.gen_range(0..800);
        if faulty && rng.gen_bool(0.15) {
            record.fault = if rng.gen_bool(0.5) {
                Fault::Before
            } else {
                Fault::LostReply
            };
        }
        // Without faults, one commit at the very end is the reference.
        if faulty && rng.gen_bool(0.5) || done {
            if done {
                writer.flush();
            }
            let report = writer.write_due(&mut record, now);
            if !report.errors.is_empty() {
                counts.failures += 1;
                counts.lost_replies += u64::from(record.fault == Fault::LostReply);
            }
            for settled in report.settled {
                let index = usize::from(settled.session_id == SESSIONS[1]);
                sources[index].durable_ops.extend(settled.ops);
            }
        }
        record.fault = Fault::None;
        for ack in writer.acks_due() {
            let stored = record.durable(&ack.session_id, &ack.position.worker_epoch);
            assert!(ack.position.durable <= stored, "acknowledged beyond D");
            if faulty && rng.gen_bool(0.7) {
                continue; // not sent yet
            }
            writer.ack_sent(&ack);
            if faulty && rng.gen_bool(0.3) {
                counts.lost_acks += 1;
                continue;
            }
            let index = usize::from(ack.session_id == SESSIONS[1]);
            let acknowledged = &mut sources[index].acknowledged;
            acknowledged.insert(ack.position.worker_epoch, ack.position.durable);
        }
        if faulty && rng.gen_bool(0.04) {
            counts.crashes += 1;
            counts.mid_history += u64::from(!done);
            writer = TranscriptWriter::new(policy);
            // The writer's memory is what a crash loses; opening the ledger
            // again costs more and changes less.
            if rng.gen_bool(0.1) {
                record.reopen();
            }
            open_all(&mut writer, &mut record);
            sources.iter_mut().for_each(Source::crash);
        } else if done && writer.next_due_ms().is_none() {
            return record;
        }
    }
}

/// Every fork reads what it saw, also once its parent is deleted, and with the
/// last fork nothing is left.
fn check_forks(record: &mut TestRecord, session: &str, forks: &BTreeMap<String, Rows>) {
    for deleted in [false, true] {
        if deleted {
            record.write(|tx| sqlite::delete(tx, session, 1));
        }
        for (fork, seen) in forks {
            assert_eq!(&record.page(session, Reader::Fork(fork)), seen, "{fork}");
        }
    }
    let mut left: Vec<_> = forks.iter().collect();
    while let Some((fork, _)) = left.pop() {
        record.write(|tx| sqlite::release_fork(tx, session, fork));
        for (fork, seen) in &left {
            assert_eq!(&record.page(session, Reader::Fork(fork)), *seen, "{fork}");
        }
    }
}

#[test]
fn any_split_into_crash_and_resume_stores_the_same_record() {
    let mut counts = Counts::default();
    let (mut entries, mut objects, mut forks) = (0, 0, 0);
    for seed in 0..CASES {
        let mut rng = StdRng::seed_from_u64(seed);
        let scripts = [script(&mut rng), script(&mut rng)];
        entries += scripts[0].entries.len() + scripts[1].entries.len();
        println!("seed {seed}");
        let mut crashed = check(&scripts, &mut rng, &mut counts);
        objects += crashed.rows("SELECT 1 FROM core_objects").len();
        for (session, script) in SESSIONS.iter().zip(&scripts) {
            forks += script.forks.len();
            check_forks(&mut crashed, session, &script.forks);
        }
        assert!(crashed.dump().is_empty(), "seed {seed}: something is left");
    }
    println!("{CASES} cases, {entries} entries, {objects} objects, {forks} forks, {counts:?}");
    // The run is worthless if the faults it is about never happen.
    assert!(counts.mid_history > CASES, "{counts:?}");
    assert!(counts.failures > CASES / 2, "{counts:?}");
    assert!(counts.lost_replies > CASES / 4, "{counts:?}");
    assert!(counts.lost_acks > CASES / 2, "{counts:?}");
    assert!(objects > 100 && forks > 600, "{objects} {forks}");
}
