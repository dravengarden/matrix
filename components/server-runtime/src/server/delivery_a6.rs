//! Bounded exploration of committed session decisions. The fake Machine and
//! transcript outlive the Controller. Neither is reconstructed from Sent.
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

use crate::matrix_session_rules::{
    Now, Rules, Status,
    proof::{About, Known, Proof, Said, Source, prove},
    queue::Drain,
    session::{
        Command, Context, Effect, Facts, Identity, Input, Kind, New, NoticeRow, Origin, Session,
        Stage, State, Text,
    },
    stop,
    work::NoticeSource,
};

const IDS: [&str; 2] = ["prompt", "completion"];
const BODIES: [&str; 2] = ["person\nsecond line", "notice\nsecond line"];

fn index(id: &str) -> usize {
    IDS.iter().position(|&known| known == id).unwrap()
}

fn intake(i: usize) -> Command {
    if i == 1 {
        return Command::Tell {
            notice: IDS[i].into(),
            source: NoticeSource::BackgroundCommand,
            clear_generation: Some(0),
            ends: None,
            reports: true,
            stored: None,
        };
    }
    Command::Submit {
        new: New {
            id: IDS[i].into(),
            cmid: Some("message".into()),
            kind: Kind::Prompt,
            text: Text::Given,
        },
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    }
}

fn drain() -> Command {
    Command::Drain {
        by: Drain::Automatic,
        row: None,
        revive: false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Attempt {
    item: usize,
    epoch: u64,
}

// Canonical command numbers are assigned in order of reservation. Each
// invocation of the sink appends one independent frame.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct Machine {
    frames: Vec<(usize, u8, &'static str)>,
    echo: [Option<&'static str>; 2],
}

impl Machine {
    fn write(&mut self, command: usize, worker: u8, body: &'static str) {
        self.frames.push((command, worker, body));
    }
}

#[derive(Clone)]
struct Home {
    state: State,
    notice: Option<NoticeRow>,
    bodies: [Option<&'static str>; 2],
    commands: Vec<Attempt>,
}

impl Home {
    fn pair(first: usize) -> Self {
        let mut home = Self {
            state: State::new(Identity::default(), Status::Running),
            bodies: [None; 2],
            notice: None,
            commands: vec![],
        };
        for i in [first, 1 - first] {
            assert!(home.commit(intake(i), false));
        }
        assert_eq!(home.bodies, BODIES.map(Some));
        assert_eq!(home.state.queue[0].id, IDS[first]);
        assert_eq!(home.state.queue.len(), 2);
        home
    }

    fn commit(&mut self, command: Command, open: bool) -> bool {
        self.at(command, open, 1)
    }

    fn at(&mut self, command: Command, open: bool, ms: i64) -> bool {
        let facts = Facts {
            open,
            unread: false,
            context: Context::Open,
            known: vec![],
            prompts_held: false,
        };
        let Ok(out) = Session::decide(&self.state, Input { facts, command }, Now::from_unix_ms(ms))
        else {
            return false;
        };
        self.state = out.state;
        for effect in out.effects {
            match effect {
                Effect::Put { id } => self.bodies[index(&id)] = Some(BODIES[index(&id)]),
                Effect::Drop { id } => self.bodies[index(&id)] = None,
                Effect::Notice { notice, row } => {
                    assert_eq!(notice, IDS[1]);
                    self.notice = Some(row);
                }
                Effect::Send { id, epoch, .. } => self.commands.push(Attempt {
                    item: index(&id),
                    epoch,
                }),
                other => panic!("unmodelled committed effect {other:?}"),
            }
        }
        true
    }

    fn restart(&mut self) {
        let bytes = serde_json::to_vec(&(&self.state, &self.notice)).unwrap();
        (self.state, self.notice) = serde_json::from_slice(&bytes).unwrap();
    }
}

#[test]
fn delivery_a6_retired_id_keeps_the_body_once() {
    let mut home = Home::pair(0);
    assert!(home.commit(drain(), true));
    let epoch = home.commands[0].epoch;
    assert!(home.commit(
        Command::Dropped {
            epoch,
            retired: true
        },
        false
    ));
    home.restart();
    home.commit(
        Command::Dropped {
            epoch,
            retired: true,
        },
        true,
    );
    home.commit(
        Command::Dropped {
            epoch: epoch + 1,
            retired: true,
        },
        true,
    );
    let mut repeated = intake(0);
    if let Command::Submit { new, .. } = &mut repeated {
        new.id = "replay".into();
    }
    let facts = Facts {
        open: true,
        unread: false,
        context: Context::Open,
        known: vec!["message".into()],
        prompts_held: false,
    };
    if let Ok(out) = Session::decide(
        &home.state,
        Input {
            facts,
            command: repeated,
        },
        Now::from_unix_ms(2),
    ) {
        assert!(out.effects.is_empty());
        assert_eq!(out.state, home.state);
    }
    assert_eq!(
        home.bodies,
        BODIES.map(Some),
        "retired ID, zero frames, retained bodies {:?}",
        home.bodies
    );
    let [draft] = home.state.drafts.as_slice() else {
        panic!("expected one recovery draft")
    };
    assert_eq!(draft.kind, Kind::Recovery);
    assert_eq!(draft.id, IDS[0]);
    assert!(draft.schedule.is_none());
    assert_eq!(home.commands.len(), 1);
    assert_eq!(home.state.queue[0].id, IDS[1]);
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Phase {
    Ready,
    Reserved,
    Written,
    Heard,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct Environment {
    phase: Phase,
    worker: u8,
    connection: u8,
    restarted: bool,
    ended: bool,
    proved: [bool; 2],
}

#[derive(Clone)]
struct Node {
    home: Home,
    sink: Machine,
    env: Environment,
    path: Vec<&'static str>,
}

impl Node {
    fn root(first: usize) -> Self {
        Self {
            home: Home::pair(first),
            sink: Machine::default(),
            env: Environment {
                phase: Phase::Ready,
                worker: 0,
                connection: 0,
                restarted: false,
                ended: false,
                proved: [false; 2],
            },
            path: vec![],
        }
    }

    fn next(&self, name: &'static str) -> Self {
        let mut next = self.clone();
        next.path.push(name);
        next
    }

    fn apply(&self, name: &'static str, command: Command, phase: Phase) -> Self {
        let mut next = self.next(name);
        if next.home.commit(command, self.env.connection != 1) {
            next.env.phase = phase;
        }
        if next.home.commands.len() > self.home.commands.len() {
            next.env.phase = Phase::Reserved;
            next.env.ended = false;
            next.env.proved[next.home.commands.last().unwrap().item] = false;
        }
        next
    }

    fn successors(&self, mut visit: impl FnMut(Self)) {
        let env = self.env;
        // A transcript can show an earlier write after its proved return,
        // even while a new command waits or a successor is in flight.
        for (i, cmid) in ["message", IDS[1]].into_iter().enumerate() {
            if self.sink.echo[i].is_some() {
                continue;
            }
            if self.sink.frames.iter().any(|(n, _, _)| {
                let old = self.home.commands[*n - 1];
                old.item == i
                    && self
                        .home
                        .state
                        .sent
                        .as_ref()
                        .is_none_or(|s| s.epoch != old.epoch)
            }) {
                let mut late = self.apply(
                    "late echo",
                    Command::Shown {
                        cmid: cmid.into(),
                        origin: None,
                    },
                    env.phase,
                );
                late.sink.echo[i] = Some(BODIES[i]);
                visit(late);
            }
        }
        if !env.restarted {
            let mut next = self.next("restart");
            next.env.restarted = true;
            next.home.restart();
            if matches!(env.phase, Phase::Reserved | Phase::Written) {
                let epoch = next.home.commands.last().unwrap().epoch;
                assert!(next.home.commit(Command::Unconfirmed { epoch }, false));
                next.env.phase = Phase::Heard;
            }
            visit(next);
        }
        if env.connection < 2 {
            let mut next = self.next(if env.connection == 0 {
                "disconnect"
            } else {
                "reconnect"
            });
            next.env.connection += 1;
            visit(next);
        }
        if env.connection == 1 {
            return;
        }
        if env.worker == 0 {
            let mut next = self.next("replace");
            next.env.worker = 1;
            visit(next);
        }
        if self.home.state.sent.is_none() {
            if !self.home.state.queue.is_empty() {
                visit(self.apply("drain", drain(), Phase::Ready));
            }
            return;
        }
        let &Attempt { item, epoch } = self.home.commands.last().unwrap();
        let cmid = self
            .home
            .state
            .sent
            .as_ref()
            .unwrap()
            .item
            .cmid
            .clone()
            .unwrap();
        let number = self.home.commands.len();
        match env.phase {
            Phase::Ready => unreachable!(),
            Phase::Reserved => {
                let proof = prove(
                    About::Current,
                    Source::BeforeWrite,
                    Said::Refused,
                    Known {
                        written: false,
                        used: false,
                        settled: false,
                    },
                );
                assert_eq!(proof, Proof::NotWritten);
                assert!(!proof.costs_a_try());
                let mut local = self.apply(
                    "local veto",
                    Command::Returned {
                        epoch,
                        keeps_request: true,
                        passes: true,
                        reason: None,
                    },
                    Phase::Ready,
                );
                local.env.proved[item] = true;
                assert_eq!(local.sink, self.sink);
                visit(local);
                // The agent showed an earlier attempt, so this one writes nothing.
                if self.home.state.sent.as_ref().unwrap().stage != Stage::Leaving {
                    let nothing = Command::Dropped {
                        epoch,
                        retired: false,
                    };
                    visit(self.apply("stopped", nothing, Phase::Ready));
                    return self.observations(item, epoch, number, cmid, visit);
                }
                let mut sent = self.next("write");
                sent.sink
                    .write(number, env.worker, self.home.bodies[item].unwrap());
                sent.env.phase = Phase::Written;
                visit(sent);
            }
            Phase::Written => {
                visit(self.apply(
                    "ack",
                    Command::Delivered {
                        epoch,
                        from_seq: Some(1),
                    },
                    Phase::Heard,
                ));
                visit(self.apply("uncertain", Command::Unconfirmed { epoch }, Phase::Heard));
                self.returns(item, epoch, &mut visit);
            }
            Phase::Heard => {
                if self.sink.echo[item].is_none() {
                    visit(self.apply(
                        "connected absence",
                        Command::NoTrace {
                            epoch,
                            absent: vec![cmid.clone()],
                            own: vec![cmid.clone()],
                        },
                        Phase::Ready,
                    ));
                }
            }
        }
        self.observations(item, epoch, number, cmid, visit);
    }

    fn returns(&self, item: usize, epoch: u64, visit: &mut impl FnMut(Self)) {
        let current = self.sink.frames.last().unwrap().1 == self.env.worker;
        let used = self.sink.echo[item].is_some();
        for (name, source, said, exact) in [
            ("proved return", Source::ItsWorker, Said::NotUsed, true),
            ("broker refusal", Source::Machine, Said::NotUsed, true),
            (
                "unclear refusal",
                Source::Unattributed,
                Said::Refused,
                false,
            ),
            (
                "connected refusal",
                if current {
                    Source::ItsWorker
                } else {
                    Source::OtherWorker
                },
                Said::Refused,
                current,
            ),
        ] {
            let known = Known {
                written: true,
                used,
                settled: false,
            };
            let proof = prove(About::Current, source, said, known);
            assert_eq!(proof.permits_another(), exact && !used, "{name} {known:?}");
            assert_eq!(proof.costs_a_try(), exact && !used);
            if proof.permits_another() {
                let mut back = self.apply(
                    name,
                    Command::Returned {
                        epoch,
                        keeps_request: true,
                        passes: true,
                        reason: None,
                    },
                    Phase::Ready,
                );
                back.env.proved[item] = true;
                visit(back);
            } else {
                visit(self.apply(name, Command::Unconfirmed { epoch }, Phase::Heard));
            }
            // A duplicate can only observe an already committed settlement.
            assert!(
                !prove(
                    About::Current,
                    source,
                    said,
                    Known {
                        settled: true,
                        ..known
                    }
                )
                .permits_another()
            );
            assert_eq!(prove(About::Another, source, said, known), Proof::Elsewhere);
        }
    }

    fn observations(
        &self,
        item: usize,
        epoch: u64,
        number: usize,
        cmid: String,
        mut visit: impl FnMut(Self),
    ) {
        let env = self.env;
        if matches!(env.phase, Phase::Written | Phase::Heard) {
            if !env.ended {
                for (name, command) in [
                    ("end", Command::Over { epoch: Some(epoch) }),
                    ("idle", Command::WorkerIdle { epoch }),
                    (
                        "exit",
                        Command::StatusChanged {
                            to: Status::Exited,
                            reason: stop::Reason::Other,
                            by_restart: false,
                        },
                    ),
                ] {
                    let mut next = self.apply(name, command, env.phase);
                    if next.home.commands.len() == number {
                        next.env.ended = true;
                    }
                    visit(next);
                }
            }
            if self.sink.echo[item].is_none() {
                let mut next = self.apply("echo", Command::Shown { cmid, origin: None }, env.phase);
                next.sink.echo[item] = Some(BODIES[item]);
                visit(next);
            }
        }
    }
}

#[derive(Default, Debug)]
struct Report {
    states: usize,
    edges: usize,
    coverage: BTreeMap<&'static str, usize>,
    failures: BTreeMap<(&'static str, &'static str), String>,
}

impl Report {
    fn check(&mut self, before: &Node, after: &Node) {
        let step = *after.path.last().unwrap();
        *self.coverage.entry(step).or_default() += 1;
        self.edges += 1;
        let mut report = |reason, item| {
            self.failures.entry((reason, IDS[item])).or_insert_with(|| {
                format!(
                    "{:?} frames={:?} bodies={:?}",
                    after.path, after.sink.frames, after.home.bodies
                )
            });
        };
        for (i, body) in BODIES.iter().enumerate() {
            if after.home.bodies[i] != Some(*body) && after.sink.echo[i] != Some(*body) {
                report("lost body", i);
            }
            let queued = after
                .home
                .state
                .queue
                .iter()
                .chain(&after.home.state.drafts)
                .filter(|it| it.id == IDS[i])
                .count();
            let live = after
                .home
                .state
                .sent
                .as_ref()
                .is_some_and(|sent| sent.item.id == IDS[i]);
            if queued + usize::from(live) > 1 {
                report("two owners", i);
            }
        }
        for cmd in &after.home.commands[before.home.commands.len()..] {
            if before
                .home
                .commands
                .iter()
                .any(|prior| prior.item == cmd.item)
                && (!before.env.proved[cmd.item] || before.sink.echo[cmd.item].is_some())
            {
                report("new command without proof", cmd.item);
            }
        }
        for &(command, _, _) in &after.sink.frames[before.sink.frames.len()..] {
            let item = after.home.commands[command - 1].item;
            if before.sink.echo[item].is_some() {
                report("frame after echo", item);
            }
        }
        if let Some(&(command, _, _)) = after.sink.frames.last()
            && after.sink.frames.iter().filter(|f| f.0 == command).count() > 1
        {
            report("second frame", after.home.commands[command - 1].item);
        }
    }
}

// Check all three clock cuts at each deadline. With only silence the
// actor cannot construct proof of non-use. These probes need no separate
// graph nodes when the entire durable result is identical.
fn silence(home: &Home, connected: bool, report: &mut Report) {
    for boundary in [15_000, 30_000, 60_000] {
        for ms in [boundary - 1, boundary, boundary + 1] {
            let mut later = home.clone();
            later.at(drain(), connected, ms);
            assert_eq!(
                later.commands, home.commands,
                "silence granted an attempt at {ms}"
            );
            assert_eq!(
                later.state.sent, home.state.sent,
                "silence cleared the attempt at {ms}"
            );
            assert_eq!(later.bodies, home.bodies);
            assert_eq!(later.notice, home.notice);
            assert_eq!(
                later.state, home.state,
                "deadline changed durable state at {ms}"
            );
            *report.coverage.entry("silence").or_default() += 1;
        }
    }
}

fn stale(home: &Home, epoch: u64, report: &mut Report) {
    for command in [
        Command::Delivered {
            epoch,
            from_seq: Some(1),
        },
        Command::Over { epoch: Some(epoch) },
        Command::WorkerIdle { epoch },
        Command::Returned {
            epoch,
            keeps_request: true,
            passes: true,
            reason: None,
        },
        Command::NoTrace {
            epoch,
            absent: vec!["message".into(), IDS[1].into()],
            own: vec![],
        },
    ] {
        let mut next = home.clone();
        for _ in 0..2 {
            next.commit(command.clone(), true);
            assert_eq!(next.commands, home.commands, "stale {command:?}");
            assert_eq!(next.bodies, home.bodies, "stale {command:?}");
            assert_eq!(next.notice, home.notice, "stale {command:?}");
            assert_eq!(next.state, home.state, "stale {command:?}");
            *report.coverage.entry("stale").or_default() += 1;
        }
    }
}

fn explore(first: usize, start: Instant) -> Report {
    let mut todo = VecDeque::from([Node::root(first)]);
    let mut seen = HashSet::new();
    let mut report = Report::default();
    let mut probed = HashSet::new();
    while let Some(node) = todo.pop_front() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "search timeout {report:?}"
        );
        report.states += 1;
        // These probes call only Session with committed facts. Worker and
        // socket history cannot affect them once open and the rows match.
        let h = &node.home;
        if let Some(sent) = &h.state.sent {
            let open = node.env.connection != 1;
            let key = serde_json::to_vec(&(&h.state, &h.notice, h.bodies, open)).unwrap();
            if probed.insert(key) {
                silence(h, open, &mut report);
                stale(h, sent.epoch + 1, &mut report);
                if sent.epoch > 1 {
                    stale(h, sent.epoch - 1, &mut report);
                }
            }
        }
        node.successors(|next| {
            // The experiment ends at the second attempt for either item.
            if (0..2).any(|i| {
                next.home
                    .commands
                    .iter()
                    .filter(|cmd| cmd.item == i)
                    .count()
                    > 2
            }) {
                return;
            }
            report.check(&node, &next);
            // Record every shortest bad edge but never explore a fictitious
            // suffix that would need a body that was already destroyed.
            if (0..2).any(|i| next.home.bodies[i].is_none() && next.sink.echo[i].is_none()) {
                return;
            }
            let h = &next.home;
            let snapshot = serde_json::to_vec(&(&h.state, &h.notice)).unwrap();
            if seen.insert((
                snapshot,
                h.bodies,
                h.commands.clone(),
                next.env,
                next.sink.clone(),
            )) {
                todo.push_back(next);
            }
        });
    }
    report
}

#[test]
fn delivery_a6_committed_decisions() {
    let start = Instant::now();
    let reports = std::thread::scope(|scope| {
        let prompt = scope.spawn(|| explore(0, start));
        let notice = explore(1, start);
        [prompt.join().unwrap(), notice]
    });
    eprintln!(
        "delivery_a6_ two search threads {:?} {reports:#?}",
        start.elapsed()
    );
    assert!(start.elapsed() < Duration::from_secs(60));
    for report in &reports {
        for required in [
            "late echo",
            "silence",
            "stale",
            "local veto",
            "stopped",
            "unclear refusal",
            "broker refusal",
            "connected refusal",
            "write",
            "ack",
            "echo",
            "uncertain",
            "end",
            "exit",
            "idle",
            "proved return",
            "restart",
            "connected absence",
        ] {
            assert!(report.coverage.contains_key(required), "{required}");
        }
        assert!(report.failures.is_empty(), "{:?}", report.failures);
    }
}
