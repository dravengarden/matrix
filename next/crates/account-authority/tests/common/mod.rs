//! Fakes: a policy, a store that can crash, a clock and a stream.
#![allow(dead_code)]
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use account_authority::{
    Alone, Answer, Aside, Attempt, Authority, By, Carried, Clock, Extra, Failed, Kind, Lift,
    Limits, Login, Now, Place, Points, Policy, Refusal, Report, Reported, Sent, Signal, SignalRule,
    State, Step, Store, Stream, Taken,
};

pub const ACCOUNT: &str = "account";
pub const SECOND: u64 = 1_000;
pub const MINUTE: u64 = 60 * SECOND;
pub const HOUR: u64 = 60 * MINUTE;

pub fn place() -> Place {
    Place {
        machine: "machine".into(),
        exit: "exit".into(),
        network: "net".into(),
    }
}

fn rule(reason: &str, lift: Lift) -> SignalRule {
    SignalRule {
        reason: reason.into(),
        lift,
        least_ms: 0,
        untold_ms: HOUR,
        by_group: lift == Lift::Time,
    }
}

/// The times are the strictest in use; the counts are small to reach them.
pub fn policy() -> Policy {
    Policy {
        start_gap_ms: 15 * SECOND,
        first_start_ms: 15 * SECOND,
        recovered_ms: MINUTE,
        brake_crashes: 2,
        brake_window_ms: 10 * MINUTE,
        brake_lets_person: true,
        limits: Limits {
            sessions_at_once: 4,
            turns_at_once: 3,
            starts_per_hour: 6,
            sessions_kept: 8,
        },
        alone: Alone {
            session: Points {
                full: 5,
                back_ms: 5 * MINUTE,
            },
            account: Points {
                full: 8,
                back_ms: 2 * MINUTE,
            },
            recovery_gap_ms: 30 * SECOND,
            unasked_gap_ms: 15 * SECOND,
            unasked_in_row: 3,
            restarts: 1,
        },
        aside: Aside {
            gap_ms: 30 * SECOND,
            after_failure_ms: 5 * MINUTE,
            per_hour: 3,
        },
        admission_needed: true,
        confirm_needed: false,
        places: BTreeSet::from([place()]),
        signals: BTreeMap::from([
            (
                "sign_in".into(),
                vec![rule("sign_in_rejected", Lift::Login)],
            ),
            ("verify".into(), vec![rule("verification", Lift::Person)]),
            ("limit".into(), vec![rule("usage_limit", Lift::Time)]),
        ]),
        unlisted_signal_holds: false,
        longest_hold_ms: 8 * 24 * HOUR,
        own_login_allowed: false,
        lease_ms: 10 * SECOND,
        write_ms: 5 * SECOND,
        cut_ms: 60,
    }
}

#[derive(Clone)]
pub struct Time(Arc<Mutex<Now>>);

impl Default for Time {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Now {
            boot: Some("boot-1".into()),
            up_ms: HOUR,
            day_ms: 1_000 * HOUR,
        })))
    }
}

impl Time {
    pub fn pass(&self, ms: u64) {
        let mut now = self.0.lock().unwrap();
        now.up_ms += ms;
        now.day_ms += ms;
    }

    pub fn set(&self, change: impl FnOnce(&mut Now)) {
        change(&mut self.0.lock().unwrap());
    }
}

impl Clock for Time {
    fn now(&self) -> Now {
        self.0.lock().unwrap().clone()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fault {
    #[default]
    None,
    /// The save fails before anything is stored.
    Before,
    /// It is stored, but nobody hears of it.
    After,
}

#[derive(Default)]
pub struct Disk {
    pub texts: BTreeMap<String, Vec<u8>>,
    pub fault: Fault,
}

type Hook = Box<dyn Fn() + Send>;

/// Its content outlives an authority, as after a crash.
#[derive(Clone, Default)]
pub struct Kept {
    pub disk: Arc<Mutex<Disk>>,
    /// Runs while a save is on its way.
    pub during: Arc<Mutex<Option<Hook>>>,
    /// Who opened each account last.
    pub owners: Arc<Mutex<BTreeMap<String, u64>>>,
}

impl Kept {
    pub fn fault(&self, fault: Fault) {
        self.disk.lock().unwrap().fault = fault;
    }

    pub fn put(&self, text: Vec<u8>) {
        let mut disk = self.disk.lock().unwrap();
        disk.texts.insert(ACCOUNT.into(), text);
    }

    pub fn text(&self) -> Vec<u8> {
        self.disk.lock().unwrap().texts[ACCOUNT].clone()
    }

    pub fn state(&self) -> State {
        State::read(&self.text()).unwrap()
    }
}

impl Store for Kept {
    fn take(&self, account: &str) -> Result<Taken, String> {
        let mut owners = self.owners.lock().unwrap();
        let owner = owners.entry(account.into()).or_default();
        *owner += 1;
        Ok(Taken {
            owner: *owner,
            state: self.disk.lock().unwrap().texts.get(account).cloned(),
        })
    }

    fn save(&self, account: &str, owner: u64, state: &[u8]) -> Result<(), String> {
        if let Some(hook) = &*self.during.lock().unwrap() {
            hook();
        }
        let owners = self.owners.lock().unwrap();
        if owners.get(account) != Some(&owner) {
            return Err("another owner".into());
        }
        let mut disk = self.disk.lock().unwrap();
        if disk.fault == Fault::Before {
            return Err("disk".into());
        }
        disk.texts.insert(account.into(), state.to_vec());
        if disk.fault == Fault::After {
            return Err("disk".into());
        }
        Ok(())
    }

    fn while_owned(&self, account: &str, owner: u64, write: &mut dyn FnMut()) -> bool {
        let owners = self.owners.lock().unwrap();
        let owned = owners.get(account) == Some(&owner);
        if owned {
            write();
        }
        owned
    }
}

pub enum Take {
    Pending,
    Bytes(usize),
    All,
    Error,
}

/// Takes what it is told to, then everything.
#[derive(Default)]
pub struct Wire {
    pub plan: VecDeque<Take>,
    pub bytes: Vec<u8>,
    pub polls: usize,
}

impl Wire {
    pub fn plan(plan: impl IntoIterator<Item = Take>) -> Self {
        Self {
            plan: plan.into_iter().collect(),
            ..Self::default()
        }
    }
}

impl Stream for Wire {
    fn poll_write(&mut self, _: &mut Context<'_>, frame: &[u8]) -> Poll<io::Result<usize>> {
        self.polls += 1;
        let count = match self.plan.pop_front().unwrap_or(Take::All) {
            Take::Pending => return Poll::Pending,
            Take::Error => return Poll::Ready(Err(io::Error::other("cut"))),
            Take::Bytes(count) => count,
            Take::All => frame.len(),
        };
        self.bytes.extend(&frame[..count]);
        Poll::Ready(Ok(count))
    }
}

pub fn context() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

pub fn finish<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).as_mut().poll(&mut context()) {
        Poll::Ready(done) => done,
        Poll::Pending => panic!("it still waits"),
    }
}

pub fn attempt(kind: Kind, session: &str, number: u64) -> Attempt {
    Attempt {
        id: format!("attempt-{number}"),
        number,
        session: session.into(),
        kind,
        worker: None,
        by: By::Person,
        place: place(),
        login: 1,
        groups: None,
    }
}

pub fn start(session: &str, number: u64) -> Attempt {
    attempt(Kind::Start, session, number)
}

pub fn to(kind: Kind, session: &str, number: u64, worker: u64) -> Attempt {
    Attempt {
        worker: Some(worker),
        ..attempt(kind, session, number)
    }
}

pub fn turn(session: &str, number: u64, worker: u64) -> Attempt {
    to(Kind::Turn, session, number, worker)
}

pub fn by(by: By, attempt: Attempt) -> Attempt {
    Attempt { by, ..attempt }
}

pub fn of(attempt: &Attempt, what: Reported) -> Report {
    Report {
        session: attempt.session.clone(),
        id: attempt.id.clone(),
        number: attempt.number,
        what,
    }
}

pub fn signal(name: &str) -> Signal {
    Signal {
        name: name.into(),
        login: None,
        group: None,
        for_ms: None,
    }
}

pub fn login(generation: u64) -> Login {
    Login {
        machine: "machine".into(),
        generation,
    }
}

/// An old owner that told everything, and nothing was wrong.
pub fn carried() -> Carried {
    Carried {
        holds: Some(Vec::new()),
        usage_limits: Some(Vec::new()),
        verification_open: Some(false),
        admitted: Some(true),
        stops_open: Some(false),
        logins: vec![login(1)],
        starts_last_hour: Some(0),
        points_used: Some(0),
        asides_last_hour: Some(0),
        aside_unclear: Some(false),
        sessions: Some(BTreeMap::new()),
    }
}

pub fn steps(carried: Carried) -> Vec<Step> {
    let proof = || "seen".into();
    vec![
        Step::Disabled { proof: proof() },
        Step::TurnsEnded { proof: proof() },
        Step::Uncertain { items: Vec::new() },
        Step::Recorded { carried },
        Step::Enabled,
    ]
}

pub struct World {
    pub kept: Kept,
    pub time: Time,
    pub policy: Policy,
    pub accounts: Arc<Authority<Kept, Time>>,
}

impl World {
    /// An account that nobody knows.
    pub fn empty(policy: Policy) -> Self {
        let (kept, time) = (Kept::default(), Time::default());
        let accounts = Arc::new(Authority::new(kept.clone(), time.clone()));
        accounts.open(ACCOUNT, policy.clone(), &[], None).unwrap();
        Self {
            kept,
            time,
            policy,
            accounts,
        }
    }

    /// Handed over, signed in, admitted and recovered.
    pub fn with(policy: Policy) -> Self {
        let world = Self::empty(policy);
        for step in steps(carried()) {
            world.hand(1, step).unwrap();
        }
        world.time.pass(11 * MINUTE);
        world
    }

    pub fn new() -> Self {
        Self::with(policy())
    }

    pub fn hand(&self, number: u64, step: Step) -> Result<Answer, Failed> {
        self.accounts.handover(ACCOUNT, number, step)
    }

    /// The process is gone, and another one opens the account.
    pub fn crash(&mut self) {
        self.reopen(false);
    }

    pub fn reopen(&mut self, older: bool) {
        self.accounts = Arc::new(Authority::new(self.kept.clone(), self.time.clone()));
        self.accounts
            .open(ACCOUNT, self.policy.clone(), &[], older.then_some(LOST))
            .unwrap();
        self.accounts.admission(ACCOUNT, Some(true)).unwrap();
    }

    /// Asks only: the lease ends here, so nothing is written.
    pub fn ask(&self, attempt: &Attempt) -> Result<(), Refusal> {
        self.accounts.admit(ACCOUNT, attempt).map(drop)
    }

    pub fn send(&self, attempt: &Attempt) -> Result<Sent, Refusal> {
        let lease = self.accounts.admit(ACCOUNT, attempt)?;
        let mut wire = Wire::default();
        Ok(finish(lease.send(&mut wire, b"frame", || Some(()))))
    }

    pub fn tell(&self, attempt: &Attempt, what: Reported) -> Answer {
        self.accounts.report(ACCOUNT, of(attempt, what)).unwrap()
    }

    /// Starts a worker that runs.
    pub fn worker(&self, session: &str, number: u64) {
        self.time.pass(15 * SECOND);
        let start = start(session, number);
        assert_eq!(self.send(&start), Ok(Sent::Written));
        self.tell(&start, Reported::Began);
    }

    pub fn state(&self) -> State {
        self.accounts.state(ACCOUNT).unwrap()
    }
}

/// What an older copy may have lost.
pub const LOST: u64 = 1_000;

pub fn extra_signal(name: &str, rule: SignalRule) -> Extra {
    Extra {
        signals: BTreeMap::from([(name.into(), rule)]),
        ..Extra::default()
    }
}
