//! Scripted text transport. Receipt storage outlives both endpoints. No sockets,
//! clocks, external accounts or credentials are used.
mod account;
mod broker;
mod records;
use account_authority::{Authority, Signal, Stream};
use machine_link::{
    Admission, Challenge, Channel, Connection, Error, Gate, Ledger, Link, Request, Source, Trust,
};
use machine_wire::{MachineEnrollRequest, MachineEnrollResponse, MachineHello};
use machine_wire::{RuntimeEvent, WorkerState};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
pub struct Accepted {
    pub number: u64,
    pub event: RuntimeEvent,
}
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Durable {
    broker: broker::Broker,
    vendor: Option<machine_link::Vendor>,
    route: Option<(String, machine_wire::ProviderAccountId)>,
    /// The account whose sign-in serves several Machines, and its newest generation.
    one_sign_in: Option<(machine_wire::ProviderAccountId, u64)>,
    records: records::Records,
    commit_barrier: Option<Arc<std::sync::Barrier>>,
    page_barrier: Option<Arc<std::sync::Barrier>>,
    transcript: BTreeMap<String, Vec<(u64, Accepted)>>,

    lost: Vec<String>,
    fail: Option<Edge>,
    leased: bool,
    paused: bool,
    enrolled: bool,
    used: BTreeSet<String>,
    /// Given at the first ask only, as when another task holds it later.
    carrier: Option<machine_wire::TraceCarrier>,
    /// Every question of a worker is over. Counts how often that was asked.
    over: Option<usize>,
    /// An End was accepted, so no prompt may leave.
    ended: bool,
    /// How many holds of a last look live. None before the first look.
    held: Option<usize>,
    /// Runs once when a writer checks its guard.
    at_guard: Option<Box<dyn FnOnce() + Send>>,
}

#[derive(Clone)]
pub struct Store(
    Arc<Mutex<Durable>>,
    Arc<Authority<account::ArcDisk, account::Time>>,
    account::ArcDisk,
);
impl Default for Store {
    fn default() -> Self {
        Self::with_large_history(false)
    }
}
impl Store {
    pub fn with_large_history(large: bool) -> Self {
        let disk = account::ArcDisk::default();
        Self(
            Default::default(),
            Arc::new(account::open(disk.clone(), large)),
            disk,
        )
    }
}

impl Store {
    pub fn pin_vendor(&self, vendor: machine_link::Vendor) {
        self.0.lock().unwrap().vendor = Some(vendor);
    }
    pub fn one_sign_in(&self, account: machine_wire::ProviderAccountId, credential: u64) {
        self.0.lock().unwrap().one_sign_in = Some((account, credential));
    }
    pub fn route(&self, launch: &machine_wire::StartSession) {
        self.0.lock().unwrap().route =
            Some((launch.provider.clone(), launch.provider_account_id.clone()));
    }
    /// The caller role in tests. The link cannot mint a committed attempt.
    pub fn approve(&self, mut request: Request) -> actor_contract::Attempt {
        let mut d = self.0.lock().unwrap();
        if let Some(row) = d.records.attempts.get(&request.attempt.attempt_id) {
            return row.request.attempt.clone();
        }
        request.attempt.number = d.records.attempts.len() as u64 + 1;
        let a = request.attempt.clone();
        d.records.approve(request);
        a
    }
    pub fn replace_owner(&self) {
        account_authority::Store::take(&self.2, account::ACCOUNT).unwrap();
    }
    pub fn fail_account_save(&self) {
        self.2
            .0
            .fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn pause(&self) {
        self.0.lock().unwrap().paused = true;
    }
    /// A person ends the worker. No frame tells the link.
    pub fn end(&self) {
        self.0.lock().unwrap().ended = true;
    }
    /// Let a test act between the last look and the write that follows it.
    pub fn at_guard(&self, run: impl FnOnce() + Send + 'static) {
        self.0.lock().unwrap().at_guard = Some(Box::new(run));
    }
    pub fn fail_commit(&self, edge: Edge) {
        self.0.lock().unwrap().fail = Some(edge);
    }
    pub fn accepted(&self, session: &str) -> Vec<Accepted> {
        self.0
            .lock()
            .unwrap()
            .transcript
            .get(session)
            .into_iter()
            .flatten()
            .map(|(_, e)| e.clone())
            .collect()
    }
    pub fn positions(&self, session: &str) -> Vec<u64> {
        self.0
            .lock()
            .unwrap()
            .transcript
            .get(session)
            .into_iter()
            .flatten()
            .map(|(p, _)| *p)
            .collect()
    }
    pub fn kept(&self) -> Vec<String> {
        self.0.lock().unwrap().lost.clone()
    }
    /// Mark the lifetime of a real Journal guard in the scripted transport.
    pub fn guard(&self) -> Result<Guard, Error> {
        let mut d = self.0.lock().unwrap();
        if d.leased || d.paused {
            return Err(Error::Busy);
        }
        d.leased = true;
        Ok(Guard(self.clone()))
    }
    pub fn leased(&self) -> bool {
        self.0.lock().unwrap().leased
    }
    pub fn link(&self) -> Link<Store> {
        Link::new("node".into(), self.clone(), self.clone())
    }
}

/// While it lives, nothing is accepted that could stop the prompt.
struct Held(Store);
impl Drop for Held {
    fn drop(&mut self) {
        let mut d = self.0.0.lock().unwrap();
        d.held = d.held.map(|n| n - 1);
    }
}

pub struct Guard(Store);
impl Gate for Guard {
    fn valid(&self) -> bool {
        let run = self.0.0.lock().unwrap().at_guard.take();
        if let Some(run) = run {
            run();
        }
        !self.0.0.lock().unwrap().paused
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().leased = false;
    }
}

impl Trust for Store {
    fn enroll(&mut self, req: MachineEnrollRequest) -> Result<MachineEnrollResponse, Error> {
        let mut d = self.0.lock().unwrap();
        if req.token != "ticket" || d.enrolled {
            return Err(Error::Untrusted);
        }
        d.enrolled = true;
        Ok(MachineEnrollResponse {
            service_id: "service".into(),
            machine_id: "node".into(),
            display_name: "fixture".into(),
            fingerprint: "test".into(),
        })
    }
    fn verify(&mut self, challenge: &Challenge, hello: &MachineHello) -> bool {
        let mut d = self.0.lock().unwrap();
        d.enrolled
            && hello.challenge_signature == Some(format!("fake-{}", challenge.nonce))
            && d.used.insert(challenge.id.clone())
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Edge {
    Before,
    After,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Direction {
    Incoming,
    Outgoing,
}

#[derive(Default)]
struct Trace {
    google: bool,
    anthropic: bool,
    stall: Option<usize>,
    bytes: usize,
    cut: Option<(usize, Edge)>,
    closed: bool,
    count: usize,
    frames: Vec<(Direction, String)>,
}

impl Trace {
    fn cross(&mut self, d: Direction, text: &str) -> Result<bool, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        self.count += 1;
        if self.cut == Some((self.count, Edge::Before)) {
            self.closed = true;
            return Err(Error::Closed);
        }
        self.frames.push((d, text.into()));
        self.closed = self.cut == Some((self.count, Edge::After));
        Ok(self.closed)
    }
}

#[derive(Clone)]
pub struct Machine {
    trace: Arc<Mutex<Trace>>,
    partial: Vec<u8>,
    store: Store,
}

impl Machine {
    pub fn new(store: &Store, cut: Option<(usize, Edge)>) -> Self {
        Self {
            store: store.clone(),
            partial: Vec::new(),
            trace: Arc::new(Mutex::new(Trace {
                cut,
                ..Trace::default()
            })),
        }
    }
    pub fn allow_anthropic(&self) {
        self.trace.lock().unwrap().anthropic = true;
    }
    pub fn allow_google(&self) {
        self.trace.lock().unwrap().google = true;
    }
    pub fn attached(&self) -> bool {
        Arc::strong_count(&self.trace) > 1
    }
    pub fn resume(&self) {
        self.trace.lock().unwrap().stall = None;
    }
    pub fn stall_after(&self, bytes: usize) {
        self.trace.lock().unwrap().stall = Some(bytes);
    }
    /// The next frame finds a broken line.
    pub fn cut_next(&self) {
        let mut trace = self.trace.lock().unwrap();
        trace.cut = Some((trace.count + 1, Edge::Before));
    }
    pub fn bytes(&self) -> usize {
        self.trace.lock().unwrap().bytes
    }
    pub fn frames(&self) -> Vec<(Direction, String)> {
        self.trace.lock().unwrap().frames.clone()
    }
    pub fn sent(&self) -> Vec<Value> {
        self.frames()
            .into_iter()
            .filter(|(d, _)| *d == Direction::Outgoing)
            .map(|(_, t)| serde_json::from_str(&t).unwrap())
            .collect()
    }
    pub fn commands(&self) -> Vec<Value> {
        self.sent()
            .into_iter()
            .filter(|v| v["frame"]["type"] == "core_command")
            .map(|v| v["frame"]["command"].clone())
            .collect()
    }
    pub fn deliver<L: Ledger>(
        &self,
        link: &Link<L>,
        conn: Connection,
        text: &str,
        now: i64,
    ) -> Result<(), Error> {
        let cut = self.trace.lock().unwrap().cross(Direction::Incoming, text);
        let result = match cut {
            Ok(_) => {
                self.store.0.lock().unwrap().broker.observe(text);
                link.receive(conn, text, now)
            }
            Err(error) => Err(error),
        };
        if cut != Ok(false) {
            let _ = link.disconnect(conn);
            return Err(Error::Closed);
        }
        result
    }
    /// Indices are the delivery order. Omit, delay, duplicate or reverse any
    /// recorded input without changing its contents.
    pub fn play(
        &self,
        link: &Link<Store>,
        conn: Connection,
        frames: &[&str],
        order: &[usize],
        now: i64,
    ) -> Result<(), Error> {
        for index in order {
            self.deliver(link, conn, frames.get(*index).ok_or(Error::Protocol)?, now)?;
        }
        Ok(())
    }
}

impl Channel for Machine {
    fn floor(&self, vendor: machine_link::Vendor) -> Result<(), String> {
        let trace = self.trace.lock().unwrap();
        if match vendor {
            machine_link::Vendor::Google => trace.google,
            machine_link::Vendor::Anthropic => trace.anthropic,
        } {
            Ok(())
        } else {
            Err("No fresh observation".into())
        }
    }
    fn floor_reply(&mut self, _: &str, _: i64) -> bool {
        let mut trace = self.trace.lock().unwrap();
        trace.google = false;
        trace.anthropic = false;
        true
    }
    fn control(&mut self, text: &str) -> Result<(), Error> {
        let value: Value = serde_json::from_str(text).unwrap();
        assert!(!matches!(
            value["frame"]["command"]["command"].as_str(),
            Some("prompt" | "ensure_session")
        ));
        self.send(text)
    }
    fn attempt(&mut self, text: &str) -> Result<bool, Error> {
        if self.trace.lock().unwrap().stall.is_some() {
            return Ok(false);
        }
        self.send(text).map(|()| true)
    }
}

impl Stream for Machine {
    fn poll_write(
        &mut self,
        _: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        use std::task::Poll;
        assert!(self.store.leased());
        if self.partial.is_empty()
            && [r#""command":"prompt""#, r#""command":"steer""#]
                .iter()
                .any(|kind| bytes.windows(kind.len()).any(|w| w == kind.as_bytes()))
        {
            // Else an End could be accepted between the last look and this byte.
            assert_ne!(self.store.0.lock().unwrap().held, Some(0));
        }
        let taken = {
            let mut trace = self.trace.lock().unwrap();
            let taken = trace.stall.map_or(bytes.len(), |limit| {
                limit.saturating_sub(trace.bytes).min(bytes.len())
            });
            if taken == 0 {
                return Poll::Pending;
            }
            trace.bytes += taken;
            taken
        };
        self.partial.extend_from_slice(&bytes[..taken]);
        if taken < bytes.len() {
            return Poll::Ready(Ok(taken));
        }
        let frame = std::mem::take(&mut self.partial);
        Poll::Ready(
            self.send(std::str::from_utf8(&frame).unwrap())
                .map(|_| taken)
                .map_err(|_| std::io::ErrorKind::BrokenPipe.into()),
        )
    }
}
impl Machine {
    fn send(&mut self, text: &str) -> Result<(), Error> {
        let value: Value = serde_json::from_str(text).map_err(|_| Error::Protocol)?;
        if value["type"] == "command" {
            assert!(matches!(
                value["command"]["command"].as_str(),
                Some(
                    "begin_native_login"
                        | "begin_login"
                        | "finalize_provider_auth_candidate"
                        | "apply_provider_auth"
                        | "execution"
                        | "managed_call_reply"
                        | "memory_relay_reply"
                        | "query_native_profile"
                        | "collect_native_usage"
                        | "collect_portable_usage"
                        | "consume_portable_reset"
                        | "cancel_login_request"
                        | "submit_login_code"
                )
            ));
        }
        if value["frame"]["type"] == "core_command" {
            assert!(self.store.leased());
            assert!(!matches!(
                value["frame"]["command"]["command"].as_str(),
                Some("stop_session" | "quiesce_account_session" | "drain_session")
            ));
        }
        let cut = self
            .trace
            .lock()
            .unwrap()
            .cross(Direction::Outgoing, text)?;
        if value["frame"]["type"] == "core_command" {
            self.store
                .0
                .lock()
                .unwrap()
                .broker
                .command(&value["frame"]["command"]);
        }
        if cut {
            return Err(Error::Closed);
        }
        Ok(())
    }
}
