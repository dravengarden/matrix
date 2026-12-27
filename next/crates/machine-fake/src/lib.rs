//! Scripted text transport. Receipt storage outlives both endpoints. No sockets,
//! clocks, external accounts or credentials are used.
mod account;
use account_authority::{Authority, Signal, Stream};
use machine_link::{
    Admission, Challenge, Channel, Connection, Error, Gate, History, Ledger, Link, Request, Source,
    Trust,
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
    history: History,
    transcript: BTreeMap<String, Vec<(u64, Accepted)>>,
    committed: Vec<Request>,
    lost: Vec<String>,
    fail: Option<Edge>,
    leased: bool,
    paused: bool,
    enrolled: bool,
    used: BTreeSet<String>,
}

#[derive(Clone)]
pub struct Store(
    Arc<Mutex<Durable>>,
    Arc<Authority<account::ArcDisk, account::Time>>,
    account::ArcDisk,
);
impl Default for Store {
    fn default() -> Self {
        let disk = account::ArcDisk::default();
        Self(
            Default::default(),
            Arc::new(account::open(disk.clone())),
            disk,
        )
    }
}

impl Store {
    /// The caller role in tests. The link cannot mint a committed attempt.
    pub fn approve(&self, mut request: Request) -> actor_contract::Attempt {
        let mut stored = self.0.lock().unwrap();
        if let Some(prior) = stored.committed.iter().find(|r| {
            r.attempt.attempt_id == request.attempt.attempt_id
                && r.action == request.action
                && r.attempt.session == request.attempt.session
        }) {
            return prior.attempt.clone();
        }
        request.attempt.number = stored.committed.len() as u64 + 1;
        let attempt = request.attempt.clone();
        stored.committed.push(request);
        attempt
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
    pub fn leased(&self) -> bool {
        self.0.lock().unwrap().leased
    }
    pub fn link(&self) -> Link<Store> {
        Link::new("node".into(), self.clone(), self.clone())
    }
}

pub struct Guard(Store);
impl Gate for Guard {
    fn valid(&self) -> bool {
        !self.0.0.lock().unwrap().paused
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().leased = false;
    }
}

impl Ledger for Store {
    type Guard = Guard;
    type Accounts = account::ArcDisk;
    type Time = account::Time;
    fn authority(&self) -> Arc<Authority<Self::Accounts, Self::Time>> {
        self.1.clone()
    }
    fn accounts(&self, _: &str) -> Result<Vec<String>, Error> {
        Ok(vec![account::ACCOUNT.into()])
    }
    fn admission(&self, _: &Request) -> Result<Admission, Error> {
        Ok(Admission {
            account: account::ACCOUNT.into(),
            provider: "fixture".into(),
            provider_account_id: Default::default(),
            place: account::place(),
            login: 1,
            by: account_authority::By::Person,
            groups: None,
            write_ms: account::WRITE_MS,
        })
    }
    fn refusal(
        &self,
        _: &str,
        frame: &machine_wire::MachineFrame,
    ) -> Result<Option<(String, Signal)>, Error> {
        let refused = matches!(frame,machine_wire::MachineFrame::Runtime{frame:machine_wire::Frame::WorkerEvent{event:machine_wire::RuntimeEvent::Update{update,..},..}} if update["signal"]=="hold");
        Ok(refused.then(|| {
            (
                account::ACCOUNT.into(),
                Signal {
                    name: "hold".into(),
                    group: None,
                    login: None,
                    for_ms: None,
                },
            )
        }))
    }
    fn load(&self) -> Result<History, Error> {
        Ok(self.0.lock().unwrap().history.clone())
    }
    fn keep(&mut self, raw: &str) -> Result<(), Error> {
        self.0.lock().unwrap().lost.push(raw.into());
        Ok(())
    }
    fn commit_event(&mut self, next: &History, source: Source<'_>) -> Result<(), Error> {
        self.save(next, None, Some(source)).map(drop)
    }
    fn commit(&mut self, next: &History, request: Option<&Request>) -> Result<Guard, Error> {
        self.save(next, request, None)
    }
}
impl Store {
    fn save(
        &self,
        next: &History,
        request: Option<&Request>,
        source: Option<Source<'_>>,
    ) -> Result<Guard, Error> {
        let mut d = self.0.lock().unwrap();
        let fail = d.fail.take();
        if fail == Some(Edge::Before) || d.leased || d.history.revision() + 1 != next.revision() {
            return Err(Error::Storage);
        }
        if let Some(req) = request
            && !d.committed.contains(req)
        {
            return Err(Error::Untrusted);
        }
        let bytes = serde_json::to_vec(next).map_err(|_| Error::Storage)?;
        d.history = serde_json::from_slice(&bytes).map_err(|_| Error::Storage)?;
        if let Some(source) = source {
            // Stand in for the native transcript's selection and numbering.
            if let Some(event) = source.event {
                if matches!(
                    event,
                    RuntimeEvent::TurnStarted { .. }
                        | RuntimeEvent::TurnEnded { .. }
                        | RuntimeEvent::PermissionRequest { .. }
                        | RuntimeEvent::Status {
                            state: WorkerState::Exited | WorkerState::Crashed,
                            ..
                        }
                ) {
                    let rows = d.transcript.entry(source.session.into()).or_default();
                    let number = rows.len() as u64 + 1;
                    rows.push((
                        source.position,
                        Accepted {
                            number,
                            event: event.clone(),
                        },
                    ));
                }
            } else {
                d.lost.push(source.raw.into());
            }
        }
        if fail == Some(Edge::After) {
            return Err(Error::Storage);
        }
        d.leased = request.is_some();
        Ok(Guard(self.clone()))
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
    store: Store,
}

impl Machine {
    pub fn new(store: &Store, cut: Option<(usize, Edge)>) -> Self {
        Self {
            store: store.clone(),
            trace: Arc::new(Mutex::new(Trace {
                cut,
                ..Trace::default()
            })),
        }
    }
    pub fn stall_after(&self, bytes: usize) {
        self.trace.lock().unwrap().stall = Some(bytes);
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
    pub fn deliver(
        &self,
        link: &Link<Store>,
        conn: Connection,
        text: &str,
        now: i64,
    ) -> Result<(), Error> {
        let cut = self.trace.lock().unwrap().cross(Direction::Incoming, text);
        let result = match cut {
            Ok(_) => link.receive(conn, text, now),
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
    fn control(&mut self, text: &str) -> Result<(), Error> {
        let value: Value = serde_json::from_str(text).unwrap();
        assert!(!matches!(
            value["frame"]["command"]["command"].as_str(),
            Some("prompt" | "ensure_session")
        ));
        self.send(text)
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
        {
            let mut trace = self.trace.lock().unwrap();
            if let Some(limit) = trace.stall {
                if trace.bytes >= limit {
                    return Poll::Pending;
                }
                let taken = bytes.len().min(limit - trace.bytes);
                trace.bytes += taken;
                return Poll::Ready(Ok(taken));
            }
            trace.bytes += bytes.len();
        }
        Poll::Ready(
            self.send(std::str::from_utf8(bytes).unwrap())
                .map(|_| bytes.len())
                .map_err(|_| std::io::ErrorKind::BrokenPipe.into()),
        )
    }
}
impl Machine {
    fn send(&mut self, text: &str) -> Result<(), Error> {
        let value: Value = serde_json::from_str(text).map_err(|_| Error::Protocol)?;
        if value["frame"]["type"] == "core_command" {
            assert!(self.store.leased());
        }
        if self
            .trace
            .lock()
            .unwrap()
            .cross(Direction::Outgoing, text)?
        {
            return Err(Error::Closed);
        }
        Ok(())
    }
}
