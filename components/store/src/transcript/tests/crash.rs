//! Property: however a session's history is split into commits, failed commits,
//! crashes and resumes, the stored record ends the same as without any crash.
//!
//! A simulated worker keeps every event until its acknowledgement arrives and
//! replays the rest after a crash. A simulated Controller caller repeats each
//! operation it did not see become durable. Both only know what a real one
//! would know.

use std::collections::{BTreeMap, HashSet};

use rand::{Rng, SeedableRng, rngs::StdRng};
use serde_json::json;

use super::{Fault, TestRecord};
use crate::agent_model::Event;
use crate::model::Envelope;
use crate::persistence::blocks_tests::generator::random_event;
use crate::persistence::{EventReducer, persisted_event_payload};
use crate::transcript::position::Arrival;
use crate::transcript::record::{Reader, TranscriptRecord as _};
use crate::transcript::sqlite::{self, LARGE_ROW};
use crate::transcript::writer::{HubChange, MachineOutcome, TranscriptWriter, WriterPolicy};

const CASES: u64 = 800;
const SESSIONS: [&str; 2] = ["a", "b"];

#[derive(Debug, Clone)]
enum Entry {
    Machine {
        epoch: String,
        seq: u64,
        events: Vec<(Event, Option<String>)>,
    },
    Hub {
        op: String,
        change: HubChange,
    },
}

/// Now and then a text or a tool result that is stored as an Object.
fn event(rng: &mut StdRng) -> Event {
    if rng.gen_bool(0.985) {
        return random_event(rng);
    }
    let large = "x".repeat(LARGE_ROW + rng.gen_range(0..10));
    if rng.gen_bool(0.5) {
        super::text(&large)
    } else {
        Event::Update {
            update: json!({"sessionUpdate": "tool_call", "toolCallId": "t1",
                "status": if rng.gen_bool(0.5) { "completed" } else { "pending" },
                "title": large}),
        }
    }
}

/// One session's history in its only order.
fn script(rng: &mut StdRng) -> Vec<Entry> {
    let mut entries = Vec::new();
    let (mut epoch, mut seq) = (0, 0);
    // The sequence of the next event, and of the first one since a clear.
    let (mut rows, mut start) = (0, 0);
    for index in 0..rng.gen_range(1..70) {
        let op = format!("op-{index}");
        let hub = |change| Entry::Hub { op, change };
        entries.push(match rng.gen_range(0..100) {
            0..=1 => {
                start = rows;
                hub(HubChange::Clear)
            }
            2..=4 => hub(HubChange::Freeze {
                before_seq: rng.gen_range(start..=rows),
                fork_id: format!("fork-{index}"),
            }),
            5..=14 => {
                rows += 1;
                hub(HubChange::Row {
                    event: event(rng),
                    cmid: rng.gen_bool(0.5).then(|| format!("c-{index}")),
                })
            }
            roll => {
                if roll < 18 {
                    epoch += 1;
                    seq = 0;
                }
                seq += 1;
                // Most worker events become one transcript event.
                let count = *[0, 1, 1, 1, 1, 1, 2].get(rng.gen_range(0..7)).unwrap();
                rows += count;
                Entry::Machine {
                    epoch: format!("w{epoch}"),
                    seq,
                    events: (0..count).map(|_| (event(rng), None)).collect(),
                }
            }
        });
    }
    entries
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
            Entry::Machine { epoch, seq, events } => {
                let arrival = if self.seen_on_connection.insert(epoch.clone()) {
                    Arrival::First
                } else {
                    Arrival::Later
                };
                let outcome = writer
                    .machine(session, (&epoch, seq), arrival, now, || Ok(events))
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

fn run(
    scripts: &[Vec<Entry>; 2],
    rng: &mut StdRng,
    faulty: bool,
    counts: &mut Counts,
) -> TestRecord {
    let mut record = TestRecord::new();
    let mut writer = TranscriptWriter::new(WriterPolicy::default());
    open_all(&mut writer, &mut record);
    let mut sources = scripts.clone().map(Source::new);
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
            writer = TranscriptWriter::new(WriterPolicy::default());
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

type Rows = BTreeMap<u64, String>;

/// The rows of today's store path for the same history, and what each fork
/// saw at the moment it was made.
fn legacy_rows(session: &str, script: &[Entry]) -> (Rows, BTreeMap<String, Rows>) {
    let mut reducer = EventReducer::default();
    let mut rows = Rows::new();
    let mut forks = BTreeMap::new();
    let mut seq = 0;
    for entry in script {
        let events = match entry {
            Entry::Machine { events, .. } => events.clone(),
            Entry::Hub { change, .. } => match change {
                HubChange::Row { event, cmid } => vec![(event.clone(), cmid.clone())],
                HubChange::Freeze {
                    before_seq,
                    fork_id,
                } => {
                    reducer.set_freeze_floor(session, *before_seq);
                    let prefix = rows.range(..before_seq);
                    let prefix = prefix.map(|(seq, row)| (*seq, row.clone())).collect();
                    forks.insert(fork_id.clone(), prefix);
                    continue;
                }
                HubChange::Clear => {
                    reducer.clear_session(session);
                    rows.clear();
                    continue;
                }
            },
        };
        for (event, cmid) in events {
            let row = reducer.reduce(Envelope {
                session_id: session.to_owned(),
                seq,
                event,
                cmid,
            });
            seq += 1;
            if let Some(row) = row {
                let payload = persisted_event_payload(&row).unwrap();
                rows.insert(row.seq, payload.to_string());
            }
        }
    }
    (rows, forks)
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
        entries += scripts[0].len() + scripts[1].len();
        let reference = run(&scripts, &mut rng, false, &mut counts);
        let mut crashed = run(&scripts, &mut rng, true, &mut counts);
        // Decisions and operations keep their order within a session.
        assert_eq!(reference.dump(), crashed.dump(), "seed {seed}");
        objects += crashed.rows("SELECT 1 FROM core_objects").len();
        for (session, script) in SESSIONS.iter().zip(&scripts) {
            let (rows, prefixes) = legacy_rows(session, script);
            let own = if script.is_empty() {
                Rows::new()
            } else {
                crashed.page(session, Reader::Session)
            };
            assert_eq!(
                own, rows,
                "seed {seed}: today's store path keeps other rows"
            );
            forks += prefixes.len();
            check_forks(&mut crashed, session, &prefixes);
        }
        assert!(crashed.dump().is_empty(), "seed {seed}: something is left");
    }
    println!("{CASES} cases, {entries} entries, {objects} objects, {forks} forks, {counts:?}");
    // The run is worthless if the faults it is about never happen.
    assert!(counts.mid_history > CASES, "{counts:?}");
    assert!(counts.failures > CASES / 2, "{counts:?}");
    assert!(counts.lost_replies > CASES / 4, "{counts:?}");
    assert!(counts.lost_acks > CASES / 2, "{counts:?}");
    assert!(objects > 200 && forks > 1_000, "{objects} {forks}");
}
